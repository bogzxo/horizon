//! `Horizon.Tests/UI/TerminalTuiTests.cs`: programs with a screen of their own written in HIDL, the runner, its keys, the
//! widgets and the programs that come with it. A program is run in a pane the way the application runs it, its bytes
//! fed to a real [`Terminal`], and what it may ask of the machine answered by a host fixture that keeps its folders,
//! settings and HIDL in memory, so nothing here reads a directory, starts a process or touches a setting of the user's.
#![cfg(feature = "hidl")]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use horizon_hidl::{Runtime, Value};
use horizon_terminal::Terminal;
use horizon_terminal::program::{ProgramOutput, TerminalProgram};
use horizon_terminal::tui::{
    NoHost, TerminalTui, TuiEntry, TuiField, TuiHost, TuiSettingsForm, parse_keys, shipped,
};

const COLUMNS: usize = 80;
const ROWS: usize = 24;

/// A program in a pane, its output fed to a terminal.
struct Pane {
    terminal: Terminal,
    out: ProgramOutput,
    program: TerminalTui,
    exit: Option<i32>,
}

impl Pane {
    fn start(program: TerminalTui) -> Self {
        let mut pane = Self {
            terminal: Terminal::new(COLUMNS, ROWS),
            out: ProgramOutput::new(),
            program,
            exit: None,
        };
        pane.program.attach(&mut pane.out, COLUMNS, ROWS);
        pane.pump();
        pane
    }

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

    /// A row of what the terminal holds, as the pane shows it.
    fn row(&self, y: usize) -> String {
        (0..COLUMNS)
            .map(|x| self.terminal.cell(x, y).map_or(' ', |cell| cell.ch))
            .collect()
    }

    fn screen(&self) -> String {
        self.program.screen_text()
    }
}

/// What the program asked of the host, kept for the test to read.
#[derive(Default)]
struct Asked {
    opened: Option<(String, i64)>,
    typed: Option<String>,
    set: Vec<String>,
}

type Shared = Rc<RefCell<Asked>>;

fn entry(name: &str, folder: &str, is_folder: bool) -> TuiEntry {
    TuiEntry {
        name: name.to_owned(),
        path: format!("{folder}/{name}"),
        folder: is_folder,
        size: if is_folder { 0 } else { 1 },
        modified: "2026-12-20 12:00".to_owned(),
        hidden: name.starts_with('.'),
    }
}

/// Folders and files held in memory.
struct Folders {
    asked: Shared,
    tree: HashMap<String, Vec<TuiEntry>>,
    start: String,
}

impl Folders {
    fn new(asked: &Shared) -> Self {
        let root = "/work/files";
        let mut tree = HashMap::new();
        tree.insert(
            root.to_owned(),
            vec![
                entry("beta.md", root, false),
                entry("alpha.txt", root, false),
                entry("sub", root, true),
            ],
        );
        tree.insert(
            format!("{root}/sub"),
            vec![entry("inside.cs", &format!("{root}/sub"), false)],
        );
        Self {
            asked: Rc::clone(asked),
            tree,
            start: root.to_owned(),
        }
    }
}

impl TuiHost for Folders {
    fn open(&mut self, path: &str, line: i64) {
        self.asked.borrow_mut().opened = Some((path.to_owned(), line));
    }

    fn type_text(&mut self, text: &str) {
        self.asked.borrow_mut().typed = Some(text.to_owned());
    }

    fn folder(&self) -> String {
        self.start.clone()
    }

    fn files(&mut self, folder: &str) -> Vec<TuiEntry> {
        self.tree.get(folder).cloned().unwrap_or_default()
    }
}

#[test]
fn keys_are_read_back_out_of_what_a_terminal_sends() {
    for (bytes, name, ctrl) in [
        ("\u{1b}[A", "up", false),
        ("\u{1b}[1;5B", "down", true),
        ("\u{1b}[5~", "pgup", false),
        ("\r", "enter", false),
        ("\u{7f}", "backspace", false),
        ("\u{15}", "u", true),
        ("\u{1b}", "escape", false),
    ] {
        let keys = parse_keys(bytes);
        assert_eq!(keys.len(), 1, "{bytes:?}");
        assert_eq!(keys[0].name, name, "{bytes:?}");
        assert_eq!(keys[0].ctrl, ctrl, "{bytes:?}");
    }
}

#[test]
fn letters_alt_and_a_paste_are_keys_too() {
    let keys = parse_keys("aB\u{1b}h\u{1b}[200~two words\u{1b}[201~");
    let names: Vec<&str> = keys.iter().map(|key| key.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "h", "paste"]);
    assert!(keys[1].shift);
    assert!(keys[2].alt);
    assert_eq!(keys[3].text, "two words");
}

#[test]
fn a_program_draws_takes_keys_and_leaves() {
    let source = r#"
let program = { name: "Counter" };
let count = 0;
func on_key(tui, key) {
    if (key.name == "q") { tui.exit(3); return; }
    count += 1;
}
func draw(tui) {
    tui.clear();
    tui.write(2, 1, `pressed {count}`, "bold red");
    tui.box(0, 3, 12, 3, "box");
}
"#;
    let mut pane = Pane::start(TerminalTui::new("counter", source, NoHost));
    assert_eq!(pane.program.name(), "Counter");
    assert!(pane.terminal.alternate_screen());
    assert!(pane.screen().contains("pressed 0"));
    assert!(pane.row(1).contains("pressed 0"), "{:?}", pane.row(1));
    assert!(pane.row(3).contains("╭ box "), "{:?}", pane.row(3));

    pane.input("xx");
    assert!(pane.row(1).contains("pressed 2"), "{:?}", pane.row(1));

    pane.input("q");
    assert!(!pane.program.is_running());
    assert!(!pane.terminal.alternate_screen());
    assert_eq!(pane.exit, Some(3));
}

#[test]
fn a_program_that_goes_wrong_says_so_and_leaves_on_a_key() {
    let source = "func draw(tui) { tui.write(0, 0, nonsense.here); }";
    let mut pane = Pane::start(TerminalTui::new("wrong", source, NoHost));
    assert!(pane.program.failed().is_some());
    assert!(pane.screen().contains("went wrong"), "{}", pane.screen());
    assert!(pane.row(0).contains("went wrong"));
    pane.input("x");
    assert!(!pane.program.is_running());
    assert!(!pane.terminal.alternate_screen());
    assert_eq!(pane.exit, Some(1));
}

// Where there are no threads and no clock a call has no limit but the interpreter's own
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_call_that_takes_longer_than_its_limit_is_stopped() {
    // Long enough for the limit and short of the interpreter's own cap on a loop
    let source = "func on_key(tui, key) { let n = 0; while (n < 900000) { n += 1; } }";
    let program = TerminalTui::new("slow", source, NoHost).with_call_limit(Duration::from_millis(5));
    let mut pane = Pane::start(program);
    assert!(pane.program.failed().is_none());
    pane.input("x");
    let failed = pane.program.failed().expect("it was stopped");
    assert!(failed.contains("was stopped"), "{failed}");
    assert!(pane.screen().contains("went wrong"));
}

#[test]
fn a_program_stuck_in_a_loop_goes_wrong_rather_than_taking_the_pane_with_it() {
    let source = "func on_key(tui, key) { while (true) { } }";
    let mut pane = Pane::start(TerminalTui::new("loop", source, NoHost));
    assert!(pane.program.failed().is_none());
    pane.input("x");
    assert!(pane.program.failed().is_some());
    assert!(pane.screen().contains("went wrong"));
    pane.input("x");
    assert_eq!(pane.exit, Some(1));
}

#[test]
fn a_timer_ticks_and_a_resize_is_told_to_the_program() {
    let source = r#"
let ticks = 0;
let size = "";
func on_start(tui) { tui.timer(0.5); }
func on_tick(tui) { ticks += 1; }
func on_resize(tui) { size = `{tui.columns()}x{tui.rows()}`; }
func draw(tui) { tui.clear(); tui.write(0, 0, `ticks {ticks} {size}`); }
"#;
    let mut pane = Pane::start(TerminalTui::new("timer", source, NoHost));
    assert!(pane.screen().contains("ticks 0"));
    pane.program.update(0.3, &mut pane.out);
    assert!(pane.screen().contains("ticks 0"));
    pane.program.update(0.3, &mut pane.out);
    assert!(pane.screen().contains("ticks 1"));
    pane.program.resize(40, 10, &mut pane.out);
    assert!(pane.screen().contains("ticks 1 40x10"), "{}", pane.screen());
}

#[test]
fn the_file_picker_narrows_goes_into_folders_and_hands_a_path_to_the_shell() {
    let asked: Shared = Rc::default();
    let program = TerminalTui::shipped("files", Folders::new(&asked)).expect("files comes with it");
    let mut pane = Pane::start(program);
    assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
    let screen = pane.screen();
    assert!(screen.contains("sub\\"), "{screen}");
    assert!(screen.contains("alpha.txt"));
    assert!(screen.contains("3 of 3"));

    pane.input("bt");
    assert!(pane.screen().contains("1 of 3"), "{}", pane.screen());
    assert!(!pane.screen().contains("alpha.txt"));

    // Escape clears what was typed, enter on the folder goes in, backspace comes back out with it picked
    pane.input("\u{1b}");
    pane.input("\r");
    assert!(pane.screen().contains("inside.cs"));
    pane.input("\u{7f}");
    assert!(pane.screen().contains("alpha.txt"));

    // Down to alpha.txt, enter opens it and leaves
    pane.input("\u{1b}[B");
    pane.input("\r");
    assert_eq!(
        asked.borrow().opened,
        Some(("/work/files/alpha.txt".to_owned(), 0))
    );
    assert!(!pane.program.is_running());
    assert_eq!(pane.exit, Some(0));

    let again_asked: Shared = Rc::default();
    let mut again = Pane::start(
        TerminalTui::shipped("files", Folders::new(&again_asked)).expect("files comes with it"),
    );
    again.input("beta");
    again.input("\t");
    assert_eq!(
        again_asked.borrow().typed.as_deref(),
        Some("/work/files/beta.md ")
    );
}

/// The settings of a terminal as a form, kept in memory, which takes a value only if it is of the kind the field is.
struct Form {
    asked: Shared,
    values: Rc<RefCell<Vec<(String, Value)>>>,
}

const THEMES: [&str; 3] = ["horizon", "solstice", "ember"];

fn field(key: &str, kind: &str, choices: &[&str]) -> TuiField {
    TuiField {
        key: key.to_owned(),
        title: key.replace('_', " "),
        kind: kind.to_owned(),
        choices: choices.iter().map(|c| (*c).to_owned()).collect(),
        help: format!("what {key} is"),
        unset: String::new(),
        group: "Display".to_owned(),
    }
}

impl TuiHost for Form {
    fn settings(&mut self) -> Option<TuiSettingsForm> {
        Some(TuiSettingsForm {
            fields: vec![
                field("theme", "choice", &THEMES),
                field("animations", "flag", &[]),
                field("text_scale", "number", &[]),
            ],
            values: self.values.borrow().clone(),
        })
    }

    fn set_setting(&mut self, key: &str, value: &Value) -> bool {
        let fits = match key {
            "theme" => value
                .as_str()
                .is_some_and(|theme| THEMES.contains(&theme)),
            "animations" => value.as_bool().is_some(),
            "text_scale" => value.as_f64().is_some(),
            _ => false,
        };
        if !fits {
            return false;
        }
        self.asked.borrow_mut().set.push(key.to_owned());
        let mut values = self.values.borrow_mut();
        match values.iter_mut().find(|(k, _)| k == key) {
            Some((_, current)) => *current = value.clone(),
            None => values.push((key.to_owned(), value.clone())),
        }
        true
    }
}

fn value_of(values: &Rc<RefCell<Vec<(String, Value)>>>, key: &str) -> Value {
    values
        .borrow()
        .iter()
        .find(|(k, _)| k == key)
        .map_or(Value::Null, |(_, v)| v.clone())
}

#[test]
fn the_settings_form_flips_a_flag_and_steps_a_choice() {
    let asked: Shared = Rc::default();
    let values = Rc::new(RefCell::new(vec![
        ("theme".to_owned(), Value::String("horizon".to_owned())),
        ("animations".to_owned(), Value::Bool(true)),
        ("text_scale".to_owned(), Value::Number(0.16)),
    ]));
    let host = Form {
        asked: Rc::clone(&asked),
        values: Rc::clone(&values),
    };
    let mut pane = Pane::start(TerminalTui::shipped("settings", host).expect("settings comes with it"));
    assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
    assert!(pane.screen().contains("theme"));

    // The first row is the theme, a choice, right steps it on
    let before = value_of(&values, "theme");
    pane.input("\u{1b}[C");
    assert_ne!(value_of(&values, "theme"), before);

    // Down to animations, a flag, enter flips it
    pane.input("\u{1b}[B");
    pane.input("\r");
    assert_eq!(value_of(&values, "animations"), Value::Bool(false));

    // text_scale is a number, enter edits it on the line at the bottom
    pane.input("\u{1b}[H");
    pane.input("\u{1b}[B\u{1b}[B");
    pane.input("\r\u{15}0.3\r");
    assert_eq!(value_of(&values, "text_scale"), Value::Number(0.3));
    assert!(asked.borrow().set.iter().any(|key| key == "text_scale"));
}

#[test]
fn the_settings_form_says_so_when_there_are_no_settings() {
    let mut pane = Pane::start(TerminalTui::shipped("settings", NoHost).expect("settings comes with it"));
    assert!(pane.program.failed().is_none());
    assert!(
        pane.screen().contains("there are no settings here"),
        "{}",
        pane.screen()
    );
    pane.input("q");
    assert!(!pane.program.is_running());
}

/// A HIDL runtime that runs the lines of a REPL and knows names to offer.
struct Repl {
    runtime: Runtime,
    printed: Rc<RefCell<String>>,
}

impl Repl {
    fn new() -> Self {
        let printed = Rc::new(RefCell::new(String::new()));
        let sink = Rc::clone(&printed);
        let runtime = Runtime::new().with_output(move |line| {
            let mut text = sink.borrow_mut();
            text.push_str(line);
            text.push('\n');
        });
        Self { runtime, printed }
    }
}

impl TuiHost for Repl {
    fn evaluate(&mut self, code: &str) -> Option<(bool, String)> {
        self.printed.borrow_mut().clear();
        let (ok, text) = self
            .runtime
            .evaluate(code, |name, _| Err(format!("'{name}' is not defined")));
        if !ok {
            return Some((false, text));
        }
        let mut said = self.printed.borrow().clone();
        said.push_str(&text);
        Some((true, said.trim_end_matches('\n').to_owned()))
    }

    fn complete(&mut self, word: &str) -> Vec<String> {
        let (prefix, start, names): (String, &str, Vec<String>) = match word.rfind('.') {
            Some(dot) => {
                let names = match self.runtime.run(&word[..dot], |_, _| Ok(Value::Null)) {
                    Ok(Value::Object(entries)) => entries.into_iter().map(|(k, _)| k).collect(),
                    _ => Vec::new(),
                };
                (word[..=dot].to_owned(), &word[dot + 1..], names)
            }
            None => (
                String::new(),
                word,
                self.runtime.globals().into_iter().map(|(k, _)| k).collect(),
            ),
        };
        let mut found: Vec<String> = names
            .into_iter()
            .filter(|name| name.starts_with(start))
            .collect();
        found.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        found.dedup();
        found.into_iter().map(|name| format!("{prefix}{name}")).collect()
    }
}

#[test]
fn the_repl_runs_a_line_and_offers_names_in_a_list_tab_takes() {
    let mut pane = Pane::start(TerminalTui::shipped("repl", Repl::new()).expect("repl comes with it"));
    assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
    pane.input("1 + 2\r");
    assert!(pane.program.failed().is_none(), "{:?}", pane.program.failed());
    assert!(pane.screen().contains("hidl > 1 + 2"), "{}", pane.screen());
    assert!(pane.screen().contains("\n3"), "{}", pane.screen());

    pane.input("let speed = 4;\r");
    pane.input("spe");
    assert!(pane.screen().contains("speed"), "{}", pane.screen());
    pane.input("\t\r");
    assert!(pane.screen().contains("\n4"), "{}", pane.screen());

    pane.input("math.flo");
    pane.input("\t(2.7)\r");
    assert!(
        pane.screen().contains("hidl > math.floor(2.7)"),
        "{}",
        pane.screen()
    );
    assert!(pane.screen().contains("\n2"), "{}", pane.screen());

    pane.input("nonsense(\r");
    assert!(pane.program.failed().is_none());
    pane.input("\u{1b}");
    assert!(!pane.program.is_running());
}

#[test]
fn the_repl_says_so_when_there_is_nowhere_to_run_hidl() {
    let mut pane = Pane::start(TerminalTui::shipped("repl", NoHost).expect("repl comes with it"));
    pane.input("1 + 2\r");
    assert!(pane.program.failed().is_none());
    assert!(
        pane.screen().contains("there is nowhere to run HIDL here"),
        "{}",
        pane.screen()
    );
}

#[test]
fn the_programs_that_come_with_it_are_all_there() {
    for name in horizon_terminal::tui::SHIPPED {
        assert!(shipped(name).is_some_and(|text| !text.is_empty()), "{name}");
    }
    assert!(shipped("widgets").is_none());
    assert!(shipped("nonsense").is_none());
}

#[test]
fn the_process_list_and_git_viewer_say_what_a_host_without_them_answers() {
    // A host that runs nothing and lists nothing is told so, the programs load and draw rather than going wrong
    for name in ["processes", "git"] {
        let pane = Pane::start(TerminalTui::shipped(name, NoHost).expect("it comes with it"));
        assert!(
            pane.program.failed().is_none(),
            "{name}: {:?}",
            pane.program.failed()
        );
    }
}
