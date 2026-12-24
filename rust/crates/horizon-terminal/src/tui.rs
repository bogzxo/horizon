//! Programs with a screen of their own written in HIDL, run inside a pane the way kitty's kittens run in kitty. The C#
//! `TerminalTui`.
//!
//! A program is a HIDL file run with a `tui` object: the screen to write into (a cell at a time or a text, in the
//! palette's colours, boxes, the cursor), its size, a timer, and what the program may want of the machine (the files of
//! a folder, a program run and what it said, the processes) and of the terminal (a file opened, a line typed into the
//! shell it came from, the settings, somewhere to run HIDL). Its functions are called as things happen, `on_start(tui)`,
//! `on_key(tui, key)` with a key as `{ name, text, ctrl, alt, shift }`, `on_resize(tui)`, `on_tick(tui)` as often as
//! `tui.timer` says, and `draw(tui)` after every one of them. The screen is the alternate one, drawn whole into cells
//! and handed to the pane as one synchronised frame, so a TUI over SSH is no different.
//!
//! The program is a [`TerminalProgram`], so it is handed the bytes a key sends and writes bytes for the pane's
//! emulator. Everything it may ask of the machine is a call to a [`TuiHost`] the application supplies, so nothing here
//! reads a folder, starts a process or touches a setting by itself, and a program that asks for what the host leaves
//! out is told there is none. `widgets.hor` (a list, a table, a text field, a panel, tabs, a menu, a progress bar, rows
//! and columns) and the programs that come with it are part of the crate ([`shipped`]).

mod host;
mod keys;
mod screen;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use horizon_hidl::{Error, Runtime, Value};

use crate::hidl::Guard;
use crate::program::{ProgramOutput, TerminalProgram};
use screen::{Screen, style_of};

pub use host::{
    GitHostConfig, LocalTuiHost, PorcelainChange, PorcelainStatus, parse_porcelain_status,
    self_process_entry,
};
pub use keys::{TuiKey, parse_keys};

/// The widgets a program includes, and the programs that come with the terminal, by file name. Most are read directly
/// from the C# terminal's `Assets/terminal/tui`; `git.hor` and `processes.hor` use narrowly adapted copies under
/// `assets/tui/` (see each file's header for its exact C# origin and rationale).
const ASSETS: &[(&str, &str)] = &[
    ("widgets.hor", include_str!("../../../../Horizon.Terminal/Assets/terminal/tui/widgets.hor")),
    ("files.hor", include_str!("../../../../Horizon.Terminal/Assets/terminal/tui/files.hor")),
    ("git.hor", include_str!("../assets/tui/git.hor")),
    ("processes.hor", include_str!("../assets/tui/processes.hor")),
    ("repl.hor", include_str!("../../../../Horizon.Terminal/Assets/terminal/tui/repl.hor")),
    ("settings.hor", include_str!("../../../../Horizon.Terminal/Assets/terminal/tui/settings.hor")),
];

/// The programs that come with the terminal, the widgets left out.
pub const SHIPPED: &[&str] = &["files", "git", "processes", "repl", "settings"];

/// The text of a program that comes with the terminal (`files`, `settings`, `repl`, `git`, `processes`).
#[must_use]
pub fn shipped(name: &str) -> Option<&'static str> {
    if !SHIPPED.contains(&name) {
        return None;
    }
    asset(&format!("{name}.hor"))
}

fn asset(file: &str) -> Option<&'static str> {
    ASSETS
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, text)| *text)
}

/// A file a program includes. Only what comes with the crate, which is all a program needs: its own file is its own.
fn include_asset(path: &str) -> Result<String, String> {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    asset(file)
        .map(str::to_owned)
        .ok_or_else(|| format!("'{path}' can't be included, only the widgets and the programs that come with the terminal can"))
}

/// An entry of a folder as a program lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuiEntry {
    pub name: String,
    pub path: String,
    pub folder: bool,
    pub size: u64,
    /// When it was changed, as the program shows it.
    pub modified: String,
    pub hidden: bool,
}

/// What a program run for it came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuiRun {
    pub code: i32,
    pub output: String,
    pub errors: String,
}

impl TuiRun {
    /// What a host that runs nothing answers.
    #[must_use]
    pub fn unavailable() -> Self {
        Self {
            code: -1,
            output: String::new(),
            errors: "programs can't be run here".to_owned(),
        }
    }
}

/// A process as a program lists it. `memory` and `threads` are `None` when the host
/// has no real measurement for them, avoiding fabricated placeholder values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuiProcess {
    pub pid: u32,
    pub name: String,
    /// Megabytes in use, or `None` when unavailable from the host.
    pub memory: Option<f32>,
    /// Thread count, or `None` when unavailable from the host.
    pub threads: Option<u32>,
}

/// One setting as the settings program shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuiField {
    pub key: String,
    pub title: String,
    /// `flag`, `choice`, `number`, `whole`, `text` or `flags`.
    pub kind: String,
    pub choices: Vec<String>,
    pub help: String,
    pub unset: String,
    pub group: String,
}

/// The settings as a form, the fields and what they are now, a field with no value yet has none in `values`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuiSettingsForm {
    pub fields: Vec<TuiField>,
    pub values: Vec<(String, Value)>,
}

impl TuiSettingsForm {
    fn to_value(&self) -> Value {
        let fields = self
            .fields
            .iter()
            .map(|field| {
                Value::Object(vec![
                    ("key".to_owned(), Value::String(field.key.clone())),
                    ("title".to_owned(), Value::String(field.title.clone())),
                    ("kind".to_owned(), Value::String(field.kind.clone())),
                    (
                        "choices".to_owned(),
                        Value::Array(field.choices.iter().cloned().map(Value::String).collect()),
                    ),
                    ("help".to_owned(), Value::String(field.help.clone())),
                    ("unset".to_owned(), Value::String(field.unset.clone())),
                    ("group".to_owned(), Value::String(field.group.clone())),
                ])
            })
            .collect();
        Value::Object(vec![
            ("fields".to_owned(), Value::Array(fields)),
            ("values".to_owned(), Value::Object(self.values.clone())),
        ])
    }
}

/// What a program with a screen of its own may ask of whoever runs it. Each answers as if there were nothing there
/// unless the application says otherwise.
pub trait TuiHost {
    /// A file opened to edit at a line, in the editor or whatever the application is.
    fn open(&mut self, _path: &str, _line: i64) {}

    /// Text typed into the shell the program was started from (a path picked, put on its prompt).
    fn type_text(&mut self, _text: &str) {}

    /// A line said in the status bar, which is also where what the program prints goes.
    fn say(&mut self, _text: &str) {}

    /// The folder it starts in.
    fn folder(&self) -> String {
        ".".to_owned()
    }

    /// The entries of a folder, in any order, hidden ones too. Nothing for a folder that can't be read.
    fn files(&mut self, _folder: &str) -> Vec<TuiEntry> {
        Vec::new()
    }

    /// The settings as a form, `None` where there are none.
    fn settings(&mut self) -> Option<TuiSettingsForm> {
        None
    }

    /// One setting set, whether the settings took it.
    fn set_setting(&mut self, _key: &str, _value: &Value) -> bool {
        false
    }

    /// A line of HIDL run for a REPL, whether it worked and what it came to or what went wrong. `None` where HIDL
    /// isn't run.
    fn evaluate(&mut self, _code: &str) -> Option<(bool, String)> {
        None
    }

    /// The names that start with a word, whole (`math.floor` for `math.fl`), the shortest first.
    fn complete(&mut self, _word: &str) -> Vec<String> {
        Vec::new()
    }

    /// A program run to its end, what it wrote and how it ended.
    fn run(&mut self, _program: &str, _arguments: &[String], _folder: Option<&str>) -> TuiRun {
        TuiRun::unavailable()
    }

    /// The processes there are.
    fn processes(&mut self) -> Vec<TuiProcess> {
        Vec::new()
    }

    /// Ends a process, whether it ended.
    fn kill(&mut self, _pid: u32) -> bool {
        false
    }
}

/// A host that has nothing to give.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHost;

impl TuiHost for NoHost {}

/// The functions of the `tui` object and how many arguments each takes at most.
const API: &[(&str, usize)] = &[
    ("columns", 0),
    ("rows", 0),
    ("clear", 0),
    ("write", 4),
    ("fill", 6),
    ("box", 7),
    ("cursor", 2),
    ("timer", 1),
    ("exit", 1),
    ("say", 1),
    ("folder", 0),
    ("files", 1),
    ("lines", 1),
    ("git_changes", 1),
    ("parent", 1),
    ("join", 2),
    ("run", 3),
    ("processes", 0),
    ("kill", 1),
    ("open", 2),
    ("type", 1),
    ("settings", 0),
    ("set_setting", 2),
    ("evaluate", 1),
    ("complete", 1),
];

/// The name a member of the `tui` object calls the host by, which no program has a reason to declare.
const HOST_NAME: &str = "__tui";

/// The program that makes the `tui` object, every member a function of the script that hands its arguments on.
fn api_source() -> String {
    let mut source = String::from("let __api = {\n");
    for (name, count) in API {
        let parameters: Vec<String> = (0..*count).map(|i| format!("a{i}")).collect();
        let declared: Vec<String> = parameters.iter().map(|p| format!("{p} = null")).collect();
        source.push_str(&format!(
            "  {name}: func({}) {{ return {HOST_NAME}.{name}({}) }},\n",
            declared.join(", "),
            parameters.join(", ")
        ));
    }
    source.push_str("}\n");
    source
}

/// What it takes to leave: the screen the shell had put back, the cursor shown.
const LEAVE: &str = "\u{1b}[?2026l\u{1b}[0m\u{1b}[?1049l\u{1b}[?25h";

/// How long one call of the program's (a key, a tick, drawing) may take before it's stopped, a program stuck in a loop
/// stops there rather than taking the terminal with it.
pub const CALL_LIMIT: Duration = Duration::from_secs(2);

/// The screen, the host and what the `tui` object changed in the call being made.
struct State {
    screen: Screen,
    host: Box<dyn TuiHost>,
    tick_every: f32,
    tick_in: f32,
    exit: Option<i32>,
}

/// A program with a screen of its own.
pub struct TerminalTui {
    name: String,
    source: String,
    runtime: Option<Runtime>,
    guard: Guard,
    api: Value,
    state: State,
    printed: Rc<RefCell<Vec<String>>>,
    running: bool,
    failed: Option<String>,
    limit: Duration,
    pending: Vec<u8>,
}

impl TerminalTui {
    /// A program by its name and its text, not run until it is attached to a pane.
    #[must_use]
    pub fn new(name: impl Into<String>, source: impl Into<String>, host: impl TuiHost + 'static) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            runtime: None,
            guard: Guard::new(),
            api: Value::Null,
            state: State {
                screen: Screen::new(80, 24),
                host: Box::new(host),
                tick_every: 0.0,
                tick_in: 0.0,
                exit: None,
            },
            printed: Rc::default(),
            running: false,
            failed: None,
            limit: CALL_LIMIT,
            pending: Vec::new(),
        }
    }

    /// One of the programs that come with the terminal, `None` for a name that isn't one.
    #[must_use]
    pub fn shipped(name: &str, host: impl TuiHost + 'static) -> Option<Self> {
        Some(Self::new(name, shipped(name)?, host))
    }

    /// How long one call of the program's may take, for a slow machine or a test that wants it short.
    #[must_use]
    pub fn with_call_limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// What went wrong, `None` while nothing has.
    #[must_use]
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// The screen as text, a row a line.
    #[must_use]
    pub fn screen_text(&self) -> String {
        self.state.screen.text()
    }

    /// Runs something of the program's for as long as the limit says. What went wrong is kept and shown on the screen.
    fn guarded<T>(
        &mut self,
        run: impl FnOnce(
            &mut Runtime,
            &mut dyn FnMut(&str, &[Value]) -> Result<Value, String>,
        ) -> Result<T, Error>,
    ) -> Option<T> {
        let runtime = self.runtime.as_mut()?;
        let state = &mut self.state;
        let mut answer = |name: &str, args: &[Value]| state.call(name, args);
        let (result, stopped) = self
            .guard
            .limited(Some(self.limit), || run(runtime, &mut answer));
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                let message = if stopped {
                    format!(
                        "it went on for more than {} seconds and was stopped",
                        seconds(self.limit)
                    )
                } else {
                    error.to_string()
                };
                self.fail(message);
                None
            }
        }
    }

    fn fail(&mut self, message: String) {
        self.failed = Some(message);
        self.show_failure();
    }

    fn show_failure(&mut self) {
        let screen = &mut self.state.screen;
        screen.clear();
        let red_bold = style_of(Some(&Value::String("red bold".to_owned())));
        let plain = style_of(Some(&Value::String("default".to_owned())));
        let dim = style_of(Some(&Value::String("dim".to_owned())));
        screen.write(0, 0, &format!("{} went wrong", self.name), red_bold);
        let columns = screen.columns();
        let limit = i64::try_from(screen.rows()).unwrap_or(i64::MAX) - 2;
        let mut y: i64 = 2;
        for line in self.failed.as_deref().unwrap_or_default().split('\n') {
            let chars: Vec<char> = line.chars().collect();
            for piece in chars.chunks(columns) {
                if y >= limit {
                    break;
                }
                screen.write(0, y, &piece.iter().collect::<String>(), plain);
                y += 1;
            }
        }
        let last = i64::try_from(screen.rows()).unwrap_or(i64::MAX) - 1;
        screen.write(0, last.min(y + 1), "any key to leave", dim);
    }

    /// The text said while a call ran, handed to the host.
    fn flush_said(&mut self) {
        let said = std::mem::take(&mut *self.printed.borrow_mut());
        for line in said {
            self.state.host.say(&line);
        }
    }

    /// What a call left to do: what it printed said, and the program left if it asked to.
    fn finish(&mut self, out: &mut ProgramOutput) {
        self.flush_said();
        if let Some(code) = self.state.exit.take() {
            self.leave(code, out);
        }
    }

    /// Leaves, the screen the shell had put back, the code said to the pane.
    fn leave(&mut self, code: i32, out: &mut ProgramOutput) {
        if !self.running {
            return;
        }
        self.running = false;
        out.write(LEAVE);
        out.exit(code);
    }

    /// The cells as one frame.
    fn present(&mut self, out: &mut ProgramOutput) {
        if self.running {
            out.write(&self.state.screen.frame());
        }
    }

    /// One of the program's functions called if it has it, and then its draw, and the frame shown.
    fn raise(&mut self, name: &str, arguments: &[Value], out: &mut ProgramOutput) {
        if self.failed.is_some() {
            return;
        }
        let function = |this: &Self, name: &str| {
            this.runtime
                .as_ref()
                .and_then(|runtime| runtime.get(name))
                .filter(|value| matches!(value, Value::Function(_)))
        };

        if let Some(function) = function(self, name) {
            let mut given = vec![self.api.clone()];
            given.extend_from_slice(arguments);
            let done = self
                .guarded(|runtime, host| runtime.call(&function, &given, host))
                .is_some();
            self.flush_said();
            if !done {
                self.present(out);
                return;
            }
            self.finish(out);
            if !self.running {
                return;
            }
        }

        if let Some(draw) = function(self, "draw") {
            let given = [self.api.clone()];
            let done = self
                .guarded(|runtime, host| runtime.call(&draw, &given, host))
                .is_some();
            self.flush_said();
            if !done {
                self.present(out);
                return;
            }
            self.finish(out);
        }

        self.present(out);
    }

    /// The text of the bytes a pane sent, a character that came in two halves kept for the rest of it.
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&self.pending) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => self.pending.len(),
        };
        let tail = self.pending.split_off(valid);
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending = tail;
        text
    }
}

/// A number of seconds as C# writes it with `0.#`.
fn seconds(limit: Duration) -> String {
    let text = format!("{:.1}", limit.as_secs_f64());
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl TerminalProgram for TerminalTui {
    fn name(&self) -> &str {
        &self.name
    }

    fn attach(&mut self, out: &mut ProgramOutput, columns: usize, rows: usize) {
        self.state.screen = Screen::new(columns, rows);
        self.running = true;

        // The alternate screen, the cursor hidden, the program's own until it ends
        out.write("\u{1b}[?1049h\u{1b}[?25l");

        let printed = Rc::clone(&self.printed);
        let mut runtime = Runtime::new()
            .with_output(move |line| printed.borrow_mut().push(line.to_owned()))
            .with_cancel(self.guard.flag())
            .with_source_name(format!("{}.hor", self.name));

        // The tui object comes first, out of the program's reach to change
        let made = runtime.run(&api_source(), |name, _| {
            Err(format!("'{name}' can't be called while the tui object is made"))
        });
        if let Err(error) = made {
            self.fail(error.to_string());
            self.present(out);
            return;
        }
        let object = runtime.get("__api").unwrap_or(Value::Null);
        runtime.reset();
        runtime.define_value("tui", &object);
        self.api = object;
        self.runtime = Some(runtime);

        let source = self.source.clone();
        let loaded = self.guarded(|runtime, host| runtime.run_with_resolver(&source, host, include_asset));
        self.flush_said();
        if loaded.is_none() {
            self.present(out);
            return;
        }

        if let Some(Value::String(name)) = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.get("program"))
            .and_then(|about| about.get("name").cloned())
        {
            self.name = name;
        }

        self.raise("on_start", &[], out);
    }

    fn input(&mut self, bytes: &[u8], out: &mut ProgramOutput) {
        if !self.running {
            return;
        }

        // Gone wrong, any key leaves
        if self.failed.is_some() {
            self.leave(1, out);
            return;
        }

        let text = self.decode(bytes);
        for key in parse_keys(&text) {
            self.raise("on_key", &[key.to_value()], out);
            if !self.running {
                return;
            }
        }
    }

    fn resize(&mut self, columns: usize, rows: usize, out: &mut ProgramOutput) {
        if columns == self.state.screen.columns() && rows == self.state.screen.rows() {
            return;
        }
        self.state.screen.resize(columns, rows);
        if self.running {
            self.raise("on_resize", &[], out);
        }
    }

    fn update(&mut self, dt: f32, out: &mut ProgramOutput) {
        if !self.running || self.state.tick_every <= 0.0 || self.failed.is_some() {
            return;
        }
        self.state.tick_in -= dt;
        if self.state.tick_in > 0.0 {
            return;
        }
        self.state.tick_in = self.state.tick_every;
        self.raise("on_tick", &[], out);
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

/* The tui object */

/// The arguments of a call to a member of the `tui` object.
struct Args<'a>(&'a [Value]);

impl Args<'_> {
    /// Whether the program gave it, one left off the end is not there.
    fn has(&self, index: usize) -> bool {
        index < self.0.len()
    }

    fn int(&self, index: usize) -> Result<i64, String> {
        match self.0.get(index) {
            Some(Value::Number(n)) => Ok(*n as i64),
            Some(other) => Err(format!(
                "argument {} should be a number, not {}",
                index + 1,
                describe(other)
            )),
            None => Err(format!("argument {} is missing", index + 1)),
        }
    }

    fn int_or(&self, index: usize, default: i64) -> Result<i64, String> {
        if self.has(index) {
            self.int(index)
        } else {
            Ok(default)
        }
    }

    fn number(&self, index: usize) -> Result<f64, String> {
        match self.0.get(index) {
            Some(Value::Number(n)) => Ok(*n),
            Some(other) => Err(format!(
                "argument {} should be a number, not {}",
                index + 1,
                describe(other)
            )),
            None => Err(format!("argument {} is missing", index + 1)),
        }
    }

    fn text(&self, index: usize) -> Result<String, String> {
        self.0
            .get(index)
            .map(display)
            .ok_or_else(|| format!("argument {} is missing", index + 1))
    }

    fn value(&self, index: usize) -> Option<&Value> {
        self.0.get(index)
    }
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "nothing",
        Value::Bool(_) => "a flag",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        Value::Vector(_) => "a vector",
        Value::Measure(..) => "a number with a unit",
        Value::Function(_) => "a function",
    }
}

/// A value as the text of it, a number without a fraction it doesn't have.
fn display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
        Value::Number(n) => n.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        other => describe(other).to_owned(),
    }
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn lines_of(text: &str) -> Vec<Value> {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_end_matches('\n')
        .split('\n')
        .map(|line| Value::String(line.to_owned()))
        .collect()
}

fn separator(path: &str) -> char {
    if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    }
}

/// The folder a path is in, nothing for a root, an empty text for a bare name.
fn parent_of(path: &str) -> Value {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let is_drive = trimmed.len() == 2 && trimmed.ends_with(':');
    if trimmed.is_empty() || is_drive {
        return Value::Null;
    }
    match trimmed.rfind(['\\', '/']) {
        None => Value::String(String::new()),
        Some(0) => Value::String(trimmed[..1].to_owned()),
        Some(at) => {
            let up = &trimmed[..at];
            if up.len() == 2 && up.ends_with(':') {
                Value::String(format!("{up}{}", &trimmed[at..=at]))
            } else {
                Value::String(up.to_owned())
            }
        }
    }
}

fn joined(first: &str, second: &str) -> String {
    let rooted = second.starts_with(['\\', '/']) || second.chars().nth(1) == Some(':');
    if first.is_empty() || rooted {
        return second.to_owned();
    }
    if first.ends_with(['\\', '/']) {
        format!("{first}{second}")
    } else {
        format!("{first}{}{second}", separator(first))
    }
}

impl State {
    /// A call the program made to a member of the `tui` object.
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let member = name
            .strip_prefix(HOST_NAME)
            .and_then(|rest| rest.strip_prefix('.'))
            .ok_or_else(|| format!("'{name}' is not defined"))?;

        // Arguments left off at the end arrive as null, and are not handed on
        let mut count = args.len();
        while count > 0 && args[count - 1] == Value::Null {
            count -= 1;
        }
        let args = Args(&args[..count]);

        match member {
            "columns" => Ok(Value::Number(self.screen.columns() as f64)),
            "rows" => Ok(Value::Number(self.screen.rows() as f64)),
            "clear" => {
                self.screen.clear();
                Ok(Value::Null)
            }
            "write" => {
                let style = style_of(args.value(3));
                let next = self
                    .screen
                    .write(args.int(0)?, args.int(1)?, &args.text(2)?, style);
                Ok(Value::Number(next as f64))
            }
            "fill" => {
                let c = if args.has(4) {
                    args.text(4)?.chars().next().unwrap_or(' ')
                } else {
                    ' '
                };
                let style = style_of(args.value(5));
                self.screen
                    .fill(args.int(0)?, args.int(1)?, args.int(2)?, args.int(3)?, c, style);
                Ok(Value::Null)
            }
            "box" => {
                let title = if args.has(4) { args.text(4)? } else { String::new() };
                let style = style_of(args.value(5));
                let heavy = matches!(args.value(6), Some(Value::Bool(true)));
                self.screen.draw_box(
                    (args.int(0)?, args.int(1)?),
                    (args.int(2)?, args.int(3)?),
                    &title,
                    style,
                    heavy,
                );
                Ok(Value::Null)
            }
            "cursor" => {
                let at = if args.has(0) {
                    Some((args.int(0)?, args.int(1)?))
                } else {
                    None
                };
                self.screen.set_cursor(at);
                Ok(Value::Null)
            }
            "timer" => {
                self.tick_every = args.number(0)?.max(0.0) as f32;
                self.tick_in = self.tick_every;
                Ok(Value::Null)
            }
            "exit" => {
                let code = args.int_or(0, 0)?;
                self.exit
                    .get_or_insert(i32::try_from(code).unwrap_or(i32::MAX));
                Ok(Value::Null)
            }
            "say" => {
                self.host.say(&args.text(0)?);
                Ok(Value::Null)
            }
            "folder" => Ok(Value::String(self.host.folder())),
            "files" => {
                let folder = if args.has(0) {
                    args.text(0)?
                } else {
                    self.host.folder()
                };
                Ok(self.files(&folder))
            }
            // A text in its lines as they are, unlike a text's split, which trims them and drops the empty ones
            "lines" => Ok(Value::Array(lines_of(&args.text(0)?))),
            "git_changes" => {
                let parsed = parse_porcelain_status(&args.text(0)?);
                let items = parsed
                    .changes
                    .into_iter()
                    .map(|change| {
                        object(vec![
                            ("staged", Value::String(change.staged.to_string())),
                            ("changed", Value::String(change.changed.to_string())),
                            ("path", Value::String(change.path)),
                            ("from", change.from.map_or(Value::Null, Value::String)),
                        ])
                    })
                    .collect();
                Ok(object(vec![
                    ("branch", Value::String(parsed.branch)),
                    ("changes", Value::Array(items)),
                ]))
            }
            "parent" => Ok(parent_of(&args.text(0)?)),
            "join" => Ok(Value::String(joined(&args.text(0)?, &args.text(1)?))),
            "run" => {
                let arguments: Vec<String> = match args.value(1) {
                    Some(Value::Array(items)) => items.iter().map(display).collect(),
                    _ => Vec::new(),
                };
                let folder = if args.has(2) { Some(args.text(2)?) } else { None };
                let ran = self.host.run(&args.text(0)?, &arguments, folder.as_deref());
                let normal = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
                Ok(object(vec![
                    ("code", Value::Number(f64::from(ran.code))),
                    ("output", Value::String(normal(&ran.output))),
                    ("errors", Value::String(normal(&ran.errors))),
                ]))
            }
            "processes" => Ok(Value::Array(
                self.host
                    .processes()
                    .into_iter()
                    .map(|process| {
                        object(vec![
                            ("pid", Value::Number(f64::from(process.pid))),
                            ("name", Value::String(process.name)),
                            (
                                "memory",
                                process
                                    .memory
                                    .map_or(Value::Null, |mb| Value::Number(f64::from(mb))),
                            ),
                            (
                                "threads",
                                process
                                    .threads
                                    .map_or(Value::Null, |count| Value::Number(f64::from(count))),
                            ),
                        ])
                    })
                    .collect(),
            )),
            "kill" => {
                let pid = u32::try_from(args.int(0)?).map_err(|_| "that is no process".to_owned())?;
                Ok(Value::Bool(self.host.kill(pid)))
            }
            "open" => {
                self.host.open(&args.text(0)?, args.int_or(1, 0)?);
                Ok(Value::Null)
            }
            "type" => {
                self.host.type_text(&args.text(0)?);
                Ok(Value::Null)
            }
            "settings" => Ok(self
                .host
                .settings()
                .map_or(Value::Null, |form| form.to_value())),
            "set_setting" => {
                let value = args.value(1).cloned().unwrap_or(Value::Null);
                Ok(Value::Bool(self.host.set_setting(&args.text(0)?, &value)))
            }
            "evaluate" => {
                let (ok, text) = self
                    .host
                    .evaluate(&args.text(0)?)
                    .unwrap_or((false, "there is nowhere to run HIDL here".to_owned()));
                Ok(object(vec![("ok", Value::Bool(ok)), ("text", Value::String(text))]))
            }
            "complete" => Ok(Value::Array(
                self.host
                    .complete(&args.text(0)?)
                    .into_iter()
                    .take(50)
                    .map(Value::String)
                    .collect(),
            )),
            other => Err(format!("the tui object has no {other}")),
        }
    }

    /// The entries of a folder, the folders first, then by name whatever the case, five thousand at the most.
    fn files(&mut self, folder: &str) -> Value {
        let mut entries = self.host.files(folder);
        entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
        entries.truncate(5000);
        Value::Array(
            entries
                .into_iter()
                .map(|entry| {
                    object(vec![
                        ("name", Value::String(entry.name)),
                        ("path", Value::String(entry.path)),
                        ("folder", Value::Bool(entry.folder)),
                        ("size", Value::Number(entry.size as f64)),
                        ("modified", Value::String(entry.modified)),
                        ("hidden", Value::Bool(entry.hidden)),
                    ])
                })
                .collect(),
        )
    }
}
