//! The tabs and their row with panes that no shell is in, fed with what a shell would write.

use std::cell::Cell;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Modifiers, MouseButton, Phase, Pointer};

use super::tasks::SHELL_STARTS_WITHIN;
use super::*;
use crate::theme::Tone;

const PROMPT: &str = "\u{1b}]133;A\u{7}$ \u{1b}]133;B\u{7}";
const BOUNDS: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 900.0,
    height: 400.0,
};

fn prints(terminal: &mut TerminalTabs, text: &str) {
    terminal.active_pane_mut().expect("a pane").feed_str(text);
}

/// A command from its line to its end. The prompt after it is the next one's.
fn runs(terminal: &mut TerminalTabs, line: &str, output: &str, code: i32) {
    prints(
        terminal,
        &format!("{line}\r\n\u{1b}]133;C\u{7}{output}\r\n\u{1b}]133;D;{code}\u{7}{PROMPT}"),
    );
}

/// What the shell was given since the last call.
fn given(terminal: &mut TerminalTabs) -> String {
    String::from_utf8(terminal.active_pane_mut().expect("a pane").take_input()).expect("text")
}

/// Terminals with these names, the last one in front, laid out once.
fn with_tabs(names: &[&str]) -> (TerminalTabs, Vec<TerminalTabId>) {
    let mut terminal = TerminalTabs::new();
    let open = |name: &&str| {
        let tab = terminal.open_default_tab(None, None, false);
        terminal.rename_tab(tab, Some((*name).to_owned()));
        tab
    };
    let tabs = names.iter().map(open).collect();
    tick(&mut terminal);
    terminal.take_events();
    (terminal, tabs)
}

fn context() -> EventCtx {
    EventCtx::new(BOUNDS, BOUNDS, true, true, false, true, Font::ui())
}

fn tick(terminal: &mut TerminalTabs) {
    terminal.tick(&mut context(), 0.016);
}

fn pointer(terminal: &mut TerminalTabs, phase: Phase, at: Vec2, button: MouseButton, time: f64) {
    let event = InputEvent::Pointer(Pointer::mouse(phase, at, button));
    terminal.event(
        &mut context(),
        &Event {
            time,
            event,
            modifiers: Modifiers::default(),
            mouse: at,
        },
    );
}

fn click(terminal: &mut TerminalTabs, at: Vec2, button: MouseButton, time: f64) {
    pointer(terminal, Phase::Move, at, button, time);
    pointer(terminal, Phase::Down, at, button, time);
    pointer(terminal, Phase::Up, at, button, time);
}

/// Where a tab or a button of the row is, found by what it is called.
fn place(terminal: &TerminalTabs, role: Role, name: &str) -> Rect {
    let node = terminal.access_node(BOUNDS).expect("it says what it is");
    let found = node.walk().find(|node| node.role == role && node.name.starts_with(name));
    found.unwrap_or_else(|| panic!("{name} in {node:?}")).bounds
}

fn names(terminal: &TerminalTabs) -> Vec<String> {
    terminal.tabs().iter().map(TerminalTab::title).collect()
}

#[test]
fn a_text_is_run_at_an_empty_prompt_and_waits_for_a_shell_that_starts() {
    let mut terminal = TerminalTabs::new();
    assert!(terminal.run_text("one").is_err(), "no terminal is open");
    terminal.open_default_tab(None, None, false);
    assert_eq!(terminal.run_text("one\ntwo\n"), Ok(()));
    assert!(terminal.give_waiting_texts(0.1));
    assert_eq!(given(&mut terminal), "");
    prints(&mut terminal, PROMPT);
    assert!(!terminal.give_waiting_texts(0.1));
    assert_eq!(given(&mut terminal), "one\rtwo\r");

    // Nothing is added to a line that somebody is writing.
    prints(&mut terminal, "ls");
    assert!(terminal.run_text("three").is_err());
    assert_eq!(given(&mut terminal), "");
    // A program that reads lines gets them, such as Python.
    prints(&mut terminal, "\r\n\u{1b}]133;C\u{7}>>> ");
    assert_eq!(terminal.run_text("three"), Ok(()));
    assert_eq!(given(&mut terminal), "three\r");
}

/// Which distributions there are is asked on the side, and the answer comes after the first terminal is open.
#[cfg(windows)]
#[test]
fn wsl_distributions_are_there_once_wsl_has_answered() {
    let (tell, asked) = std::sync::mpsc::channel::<()>();
    let mut terminal = TerminalTabs::new();
    terminal.wsl_prefetch = Some(WslPrefetch::start_with(move || {
        asked.recv().ok()?;
        Some("One\r\nTwo\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect())
    }));
    terminal.set_default_profile(Some("wsl:Two"));
    terminal.discover_machine_profiles(true);
    assert_eq!(
        terminal.usual_profile().map(|usual| usual.command.as_str()),
        Some("wsl.exe -d Two")
    );
    assert!(terminal.profile_called("wsl:One").is_none() && terminal.wants_profiles());

    tell.send(()).expect("it asks");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while terminal.wants_profiles() {
        assert!(std::time::Instant::now() < end, "the answer never arrives");
        terminal.discover_machine_profiles(true);
    }
    let ids: Vec<_> = terminal
        .profiles()
        .profiles()
        .iter()
        .map(|profile| profile.id.as_str())
        .collect();
    assert_eq!(ids.iter().filter(|id| id.starts_with("wsl:")).count(), 2, "{ids:?}");
    assert!(terminal.profile_called("cmd").is_some());
}

#[test]
fn a_shell_without_marks_gets_the_text_once_it_has_printed_something() {
    let mut terminal = TerminalTabs::new();
    terminal.open_default_tab(None, None, false);
    assert_eq!(terminal.run_text("one"), Ok(()));
    prints(&mut terminal, "C:\\>");
    assert!(terminal.give_waiting_texts(0.5));
    assert!(!terminal.give_waiting_texts(0.6));
    assert_eq!(given(&mut terminal), "one\r");
    // One that never prints anything gets it in the end.
    terminal.open_default_tab(None, None, false);
    assert_eq!(terminal.run_text("two"), Ok(()));
    assert!(!terminal.give_waiting_texts(SHELL_STARTS_WITHIN));
    assert_eq!(given(&mut terminal), "two\r");
}

#[test]
fn lines_are_pasted_once_somebody_has_agreed() {
    let mut terminal = TerminalTabs::new();
    let tab = terminal.open_default_tab(None, None, false);
    terminal.paste_in(tab, "one\ntwo", false);
    assert_eq!(given(&mut terminal), "");
    let asked = terminal.take_events();
    let asked = asked
        .iter()
        .any(|event| matches!(event, TerminalEvent::PasteOfLines { text, .. } if text == "one\ntwo"));
    assert!(asked);
    terminal.paste_in(tab, "one\ntwo", true);
    assert_eq!(given(&mut terminal), "one\rtwo");
}

#[test]
fn a_text_is_not_given_to_a_task() {
    let mut terminal = TerminalTabs::new();
    assert!(!terminal.show_a_shell());
    terminal.task_tab("build", "Build", "", None);
    assert!(!terminal.show_a_shell());
    let shell = terminal.open_default_tab(None, None, true);
    assert!(terminal.show_a_shell());
    assert_eq!(terminal.active_tab_id(), Some(shell));
}

#[test]
fn a_tab_says_how_its_last_command_stands() {
    let now = Rc::new(Cell::new(100.0));
    let clock = Rc::clone(&now);
    let (mut terminal, tabs) = with_tabs(&["shell"]);
    terminal.set_time(move || clock.get(), || "10:31".to_owned());
    let standing = |terminal: &TerminalTabs| terminal.standing_of(terminal.tab(tabs[0]).expect("a tab"));
    assert_eq!(
        standing(&terminal),
        (Tone::Neutral, String::new()),
        "nothing is known of it yet"
    );

    prints(&mut terminal, PROMPT);
    tick(&mut terminal);
    assert_eq!(standing(&terminal).0, Tone::Success);
    prints(&mut terminal, "cargo test\r\n\u{1b}]133;C\u{7}");
    tick(&mut terminal);
    assert_eq!(
        standing(&terminal),
        (Tone::Info, String::new()),
        "a short one doesn't change its words"
    );
    now.set(100.0 + 14.0 * 60.0);
    tick(&mut terminal);
    assert_eq!(standing(&terminal), (Tone::Info, "running for 14 min".to_owned()));
    assert_eq!(terminal.status().running_tabs, 1);
    prints(&mut terminal, &format!("\u{1b}]133;D;101\u{7}{PROMPT}"));
    tick(&mut terminal);
    assert_eq!(standing(&terminal), (Tone::Danger, "exit code 101".to_owned()));
    assert_eq!(terminal.status().running_tabs, 0);

    // The row says the same.
    let row = terminal.access_node(BOUNDS).expect("it says what it is");
    assert_eq!(row.find(Role::Tab, "shell").expect("its tab").value, "exit code 101");
    assert!(row.nameless().is_empty(), "{row:?}");
}

/// Shells are named after their folder, and most people have several of them in one project.
#[test]
fn terminals_in_one_folder_can_be_told_apart() {
    let now = Rc::new(Cell::new(100.0));
    let clock = Rc::clone(&now);
    let mut terminal = TerminalTabs::new();
    terminal.set_time(move || clock.get(), || "10:31".to_owned());
    let mut tabs = Vec::new();
    for _ in 0..3 {
        tabs.push(terminal.open_tab(None, Some("C:/games/yard"), false));
        prints(&mut terminal, PROMPT);
    }
    let shown = |terminal: &mut TerminalTabs| {
        tick(terminal);
        let row = terminal.access_node(BOUNDS).expect("it says what it is");
        row.walk().filter(|node| node.role == Role::Tab).map(|node| node.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(shown(&mut terminal), ["yard", "yard 2", "yard 3"]);

    // One that runs something for a while is called after it, as long as it runs.
    terminal.select_tab(tabs[1]);
    prints(&mut terminal, "hidl run --watch\r\n\u{1b}]133;C\u{7}");
    assert_eq!(shown(&mut terminal), ["yard", "yard 2", "yard 3"], "not for a short one");
    now.set(100.0 + 14.0 * 60.0);
    assert_eq!(shown(&mut terminal), ["yard", "hidl run", "yard 2"]);
    prints(&mut terminal, &format!("\u{1b}]133;D;0\u{7}{PROMPT}"));
    assert_eq!(shown(&mut terminal), ["yard", "yard 2", "yard 3"]);

    // A name that somebody gave stays as it is, and so does one that no other tab has.
    terminal.rename_tab(tabs[2], Some("yard".to_owned()));
    assert_eq!(shown(&mut terminal), ["yard", "yard 2", "yard"]);
    terminal.close_tab(tabs[0]);
    terminal.close_tab(tabs[2]);
    assert_eq!(shown(&mut terminal), ["yard"]);
}

#[test]
fn a_command_runs_again_at_every_save_but_never_into_a_line_that_is_written() {
    let (mut terminal, tabs) = with_tabs(&["shell"]);
    prints(&mut terminal, PROMPT);
    assert_eq!(terminal.toggle_on_save(tabs[0]), None, "nothing ran yet");
    runs(&mut terminal, "cargo test", "ok", 0);
    assert_eq!(terminal.toggle_on_save(tabs[0]), Some(true));
    assert_eq!(terminal.on_save_in(tabs[0]), Some("cargo test"));
    let (_, says) = terminal.standing_of(terminal.tab(tabs[0]).expect("a tab"));
    assert_eq!(says, "runs on save");

    assert_eq!(terminal.run_on_save(), (1, 0));
    assert_eq!(given(&mut terminal), "cargo test\r");
    assert_eq!(terminal.run_on_save(), (0, 0), "it was typed and hasn't ended");
    assert_eq!(given(&mut terminal), "");
    runs(&mut terminal, "cargo test", "ok", 0);
    prints(&mut terminal, "git st");
    assert_eq!(terminal.run_on_save(), (0, 1));
    assert_eq!(given(&mut terminal), "");

    assert_eq!(terminal.toggle_on_save(tabs[0]), Some(false));
    assert_eq!(terminal.on_save_in(tabs[0]), None);
}

#[test]
fn a_command_that_failed_has_a_report_and_a_first_error() {
    let (mut terminal, tabs) = with_tabs(&["shell"]);
    prints(&mut terminal, PROMPT);
    runs(
        &mut terminal,
        "cargo check",
        "error[E0308]: mismatched types\r\n --> src/main.rs:4:9",
        101,
    );
    let report = terminal.failure_report(tabs[0], None).expect("it failed");
    assert!(
        report.contains("    cargo check") && report.contains("mismatched types"),
        "{report}"
    );
    let (path, line, column) = terminal.first_error(tabs[0]).expect("it names a place");
    assert!(path.replace('\\', "/").ends_with("src/main.rs"), "{path}");
    assert_eq!((line, column), (3, 8));
    runs(&mut terminal, "ls", "main.rs", 0);
    assert_eq!(terminal.failure_report(tabs[0], None), None);
    assert_eq!(terminal.first_error(tabs[0]), None);
}

#[test]
fn the_row_brings_tabs_to_the_front_and_closes_and_names_them() {
    let (mut terminal, tabs) = with_tabs(&["one", "two", "three"]);
    let at = place(&terminal, Role::Tab, "one").center();
    click(&mut terminal, at, MouseButton::Left, 1.0);
    assert_eq!(terminal.active_tab_id(), Some(tabs[0]));
    // A second press soon after gives it another name.
    assert_eq!(terminal.take_events(), []);
    click(&mut terminal, at, MouseButton::Left, 1.2);
    let asked = TerminalEvent::RenameRequested {
        tab: tabs[0],
        current: "one".to_owned(),
    };
    assert_eq!(terminal.take_events(), [asked]);

    let at = place(&terminal, Role::Tab, "three").center();
    click(&mut terminal, at, MouseButton::Right, 3.0);
    assert_eq!(terminal.active_tab_id(), Some(tabs[2]));
    assert_eq!(terminal.take_events(), [TerminalEvent::MenuRequested { at, of_tab: true }]);

    let at = place(&terminal, Role::Tab, "two").center();
    click(&mut terminal, at, MouseButton::Middle, 4.0);
    assert_eq!(names(&terminal), ["one", "three"]);
    let tab = place(&terminal, Role::Tab, "three");
    let cross = Vec2::new(tab.right() - 16.0, tab.center().y);
    click(&mut terminal, cross, MouseButton::Left, 5.0);
    assert_eq!(names(&terminal), ["one"]);
    assert_eq!(terminal.active_tab_id(), Some(tabs[0]));
}

#[test]
fn a_tab_is_dragged_to_another_place() {
    let (mut terminal, tabs) = with_tabs(&["one", "two", "three"]);
    let from = place(&terminal, Role::Tab, "three").center();
    let to = place(&terminal, Role::Tab, "one").center() - Vec2::new(10.0, 0.0);
    pointer(&mut terminal, Phase::Down, from, MouseButton::Left, 1.0);
    for step in 1..=20 {
        pointer(
            &mut terminal,
            Phase::Move,
            from.lerp(to, step as f32 / 20.0),
            MouseButton::Left,
            1.0,
        );
        tick(&mut terminal);
    }
    pointer(&mut terminal, Phase::Up, to, MouseButton::Left, 1.0);
    assert_eq!(names(&terminal), ["three", "one", "two"]);
    assert_eq!(terminal.active_tab_id(), Some(tabs[2]));
}

#[test]
fn the_buttons_of_the_row_ask_the_program() {
    let (mut terminal, _) = with_tabs(&["one"]);
    for (name, wants) in [
        ("New Terminal", TerminalEvent::NewRequested),
        ("Split", TerminalEvent::SplitRequested),
    ] {
        let at = place(&terminal, Role::Button, name).center();
        click(&mut terminal, at, MouseButton::Left, 1.0);
        assert_eq!(terminal.take_events(), [wants]);
    }
    let at = place(&terminal, Role::Button, "Find").center();
    click(&mut terminal, at, MouseButton::Left, 2.0);
    assert!(terminal.is_finding());
    click(&mut terminal, at, MouseButton::Left, 3.0);
    assert!(!terminal.is_finding());
}

#[test]
fn a_panel_has_the_row_only_with_several_terminals() {
    let (mut terminal, _) = with_tabs(&["one"]);
    terminal.set_strip(StripShown::WhenSeveral, 36.0);
    assert_eq!(terminal.strip_height(), 0.0);
    terminal.open_default_tab(None, None, false);
    assert_eq!(terminal.strip_height(), 36.0);
    tick(&mut terminal);
    let node = terminal.access_node(BOUNDS).expect("a node");
    assert_eq!(node.walk().filter(|node| node.role == Role::Tab).count(), 2);
    assert!(node.walk().all(|node| node.role != Role::Button), "the panel has the buttons");
    let tools: Vec<String> = terminal.tools().into_iter().map(|tool| tool.id).collect();
    assert_eq!(tools, ["new_tab", "find", "split_right", "menu"]);
    let at = Vec2::new(300.0, 40.0);
    terminal.press_tool("menu", at);
    assert_eq!(terminal.take_events(), [TerminalEvent::MenuRequested { at, of_tab: false }]);
}

#[test]
fn a_program_reads_the_lines_of_its_tabs() {
    let read = Rc::new(std::cell::RefCell::new(Vec::new()));
    let lines = Rc::clone(&read);
    let mut terminal = TerminalTabs::new();
    terminal.set_on_line(move |tab, line| lines.borrow_mut().push((tab, line.to_owned())));
    let tab = terminal.open_default_tab(None, None, false);
    prints(&mut terminal, "  \u{1b}[32mLocal\u{1b}[39m:   http://local");
    assert!(read.borrow().is_empty(), "the line goes on");
    prints(&mut terminal, "host:5173/\r\n\r\n");
    assert_eq!(*read.borrow(), [(tab, "  Local:   http://localhost:5173/".to_owned())]);
}

#[test]
fn without_a_terminal_a_button_asks_for_one() {
    let mut terminal = TerminalTabs::new();
    tick(&mut terminal);
    let content = Rect {
        y: terminal.strip_height(),
        height: BOUNDS.height - terminal.strip_height(),
        ..BOUNDS
    };
    let at = terminal.empty.button_places(&Font::ui(), content)[0].center();
    click(&mut terminal, at, MouseButton::Left, 1.0);
    assert_eq!(terminal.take_events(), [TerminalEvent::NewRequested]);
}
