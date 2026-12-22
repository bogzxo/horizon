//! HIDL typed in and run, as a program in a terminal ([`LineProgram`]): the line coloured as it is typed in the
//! terminal's sixteen colours, the names the runtime knows completed after the caret, what a line comes to written
//! under it and what went wrong in red. Run in a runtime of its own unless it is handed one, which is how an editor
//! runs it in the values of the file on screen. A line that ends in an open bracket waits for the rest of it on the
//! next line.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use horizon_hidl::{Runtime, Value, write_value};
use horizon_syntax::{Highlighter, Language, SyntaxKind, SyntaxSpan};

use super::guard::Guard;
use crate::program::{LineHost, LineProgram, LineWriter};

/// The host's answer to a call the script makes to a name it never declared.
pub type HostCall = Box<dyn FnMut(&str, &[Value]) -> Result<Value, String>>;

/// The words of the language, which are no names a runtime holds.
const WORDS: &[&str] = &[
    "let", "const", "if", "else", "while", "do", "for", "in", "return", "break", "continue",
    "func", "delete", "true", "false", "null",
];

/// What `print` wrote while a line ran, collected to be shown under the line.
#[derive(Clone, Default)]
pub struct OutputSink(Rc<RefCell<String>>);

impl OutputSink {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The function to give `Runtime::with_output` for a runtime whose output is to come to the terminal.
    #[must_use]
    pub fn writer(&self) -> impl FnMut(&str) + 'static {
        let text = Rc::clone(&self.0);
        move |line: &str| {
            let mut text = text.borrow_mut();
            text.push_str(line);
            text.push('\n');
        }
    }

    fn take(&self) -> String {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// The HIDL REPL as a program of a pane, [`LineProgram`] over a [`HidlHost`].
pub type HidlRepl = LineProgram<HidlHost>;

/// A REPL in a runtime of its own.
#[must_use]
pub fn hidl_repl() -> HidlRepl {
    LineProgram::new(HidlHost::new())
}

/// A REPL in a runtime it is handed (the values of the file on screen), which the caller keeps, so the file can change
/// under it. Make the runtime with `Runtime::with_output(sink.writer())` so what it prints comes to the terminal, and
/// with `with_cancel(host.cancel_flag())` if lines are to be stopped by [`HidlHost::set_time_limit`].
#[must_use]
pub fn hidl_repl_in(runtime: Rc<RefCell<Runtime>>, sink: OutputSink, guard: Guard) -> HidlRepl {
    LineProgram::new(HidlHost::with_runtime(runtime, sink, guard))
}

/// What a line of the REPL does.
pub struct HidlHost {
    runtime: Rc<RefCell<Runtime>>,
    sink: OutputSink,
    pending: String,
    place: Option<Box<dyn Fn() -> String>>,
    host: Option<HostCall>,
    guard: Guard,
    limit: Option<Duration>,
    highlighter: Highlighter,
    name: String,
    known: Vec<String>,
}

impl Default for HidlHost {
    fn default() -> Self {
        Self::new()
    }
}

impl HidlHost {
    /// A REPL's host with a runtime of its own.
    #[must_use]
    pub fn new() -> Self {
        let sink = OutputSink::new();
        let guard = Guard::new();
        let runtime = Runtime::new()
            .with_output(sink.writer())
            .with_cancel(guard.flag());
        Self::with_runtime(Rc::new(RefCell::new(runtime)), sink, guard)
    }

    #[must_use]
    pub fn with_runtime(runtime: Rc<RefCell<Runtime>>, sink: OutputSink, guard: Guard) -> Self {
        Self {
            runtime,
            sink,
            pending: String::new(),
            place: None,
            host: None,
            guard,
            limit: None,
            highlighter: Highlighter::new(Language::Hidl),
            name: "HIDL".to_owned(),
            known: Vec::new(),
        }
    }

    /// The runtime lines are run in.
    #[must_use]
    pub fn runtime(&self) -> Rc<RefCell<Runtime>> {
        Rc::clone(&self.runtime)
    }

    /// What the prompt says before its arrow, the file it runs in for an editor, "hidl" without it.
    pub fn set_place(&mut self, place: impl Fn() -> String + 'static) {
        self.place = Some(Box::new(place));
    }

    /// Answers the calls a line makes to names it never declared (`window.open()`).
    pub fn set_host(
        &mut self,
        host: impl FnMut(&str, &[Value]) -> Result<Value, String> + 'static,
    ) {
        self.host = Some(Box::new(host));
    }

    /// What a tab running it is called ("HIDL" unless said).
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// Names the host gave the runtime (`define_function`, `define_value`), completed along with the program's own.
    pub fn set_known_names(&mut self, names: impl IntoIterator<Item = String>) {
        self.known = names.into_iter().collect();
    }

    /// How long a line may run before it is stopped, none by default. Stopping a line needs the runtime to have been
    /// made with this host's `cancel_flag`, which a runtime of its own is. Not available where there is no clock
    /// (`wasm32-unknown-unknown`).
    pub fn set_time_limit(&mut self, limit: Option<Duration>) {
        self.limit = limit;
    }

    /// The flag a runtime made elsewhere is given with `Runtime::with_cancel` to be stopped by the time limit.
    #[must_use]
    pub fn cancel_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.guard.flag()
    }

    fn prompt_text(&self) -> String {
        if self.pending.is_empty() {
            let place = self
                .place
                .as_ref()
                .map_or_else(|| "hidl".to_owned(), |f| f());
            format!("\u{1b}[36m{place}\u{1b}[0m \u{1b}[35m>\u{1b}[0m ")
        } else {
            "\u{1b}[2m... \u{1b}[0m".to_owned()
        }
    }

    fn run_program(&mut self, program: &str, out: &mut LineWriter) {
        let Ok(mut runtime) = self.runtime.try_borrow_mut() else {
            out.write("\u{1b}[31mthe runtime is busy\u{1b}[0m\n");
            return;
        };
        self.sink.take();
        let host = &mut self.host;
        let limit = self.limit;
        let (result, stopped) = self.guard.limited(limit, || {
            runtime.run(program, |name, args| match host {
                Some(host) => host(name, args),
                None => Err(format!("'{name}' is not defined")),
            })
        });
        drop(runtime);

        let printed = self.sink.take();
        if !printed.is_empty() {
            out.write(&printed);
        }
        match result {
            _ if stopped => out.write(&format!(
                "\u{1b}[31mstopped, it ran for more than {} seconds\u{1b}[0m\n",
                limit.map_or(0.0, |l| l.as_secs_f32())
            )),
            Err(error) => out.write(&format!("\u{1b}[31m{error}\u{1b}[0m\n")),
            Ok(Value::Null) => {}
            Ok(value) => {
                let shown = write_value(&value);
                if !shown.is_empty() {
                    out.write(&format!("{}\n", coloured_with(&self.highlighter, &shown)));
                }
            }
        }
    }
}

impl LineHost for HidlHost {
    fn name(&self) -> &str {
        &self.name
    }

    fn greeting(&self) -> String {
        "\u{1b}[2mHIDL, the language of Horizon. A line is run as it is given, its value written under it.\u{1b}[0m"
            .to_owned()
    }

    fn prompt(&self) -> String {
        self.prompt_text()
    }

    fn line(&mut self, given: &str, out: &mut LineWriter) {
        if matches!(given.trim(), "exit" | "exit()" | "quit") {
            out.exit(0);
            return;
        }

        self.pending.push_str(given);
        self.pending.push('\n');

        // Brackets still open, the rest of it is on the lines to come
        if depth_with(&self.highlighter, &self.pending) > 0 {
            return;
        }

        let program = std::mem::take(&mut self.pending);
        if program.trim().is_empty() {
            return;
        }
        self.run_program(&program, out);
    }

    /// Control and C gives up a statement that was waiting for its closing bracket, as well as the line.
    fn interrupted(&mut self) {
        self.pending.clear();
    }

    /// The rest of the name being typed, out of the names the runtime knows, the shortest first.
    fn complete(&mut self, text: &str) -> Option<String> {
        let start = text
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
            .last()
            .map_or(text.len(), |(at, _)| at);
        let word = &text[start..];
        if word.is_empty() {
            return None;
        }

        // After a dot it is a member of what is before it, when that reads as something
        if let Some(before) = text[..start].strip_suffix('.') {
            let from = before
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '.'))
                .last()
                .map_or(before.len(), |(at, _)| at);
            let of = &before[from..];
            if of.is_empty() {
                return None;
            }
            let mut runtime = self.runtime.try_borrow_mut().ok()?;
            return match runtime.run(of, |_, _| Err(String::new())) {
                Ok(Value::Object(entries)) => best(entries.iter().map(|(k, _)| k.as_str()), word),
                _ => None,
            };
        }

        let runtime = self.runtime.try_borrow().ok()?;
        let globals = runtime.globals();
        best(
            globals
                .iter()
                .map(|(name, _)| name.as_str())
                .chain(self.known.iter().map(String::as_str))
                .chain(WORDS.iter().copied()),
            word,
        )
    }

    fn colour(&self, text: &str) -> Option<String> {
        Some(coloured_with(&self.highlighter, text))
    }
}

fn best<'a>(names: impl Iterator<Item = &'a str>, word: &str) -> Option<String> {
    let mut best: Option<&str> = None;
    for name in names {
        if name.len() > word.len()
            && name.starts_with(word)
            && best.is_none_or(|b| name.len() < b.len())
        {
            best = Some(name);
        }
    }
    best.map(|name| name[word.len()..].to_owned())
}

/// How many brackets are open at the end of a text, strings and comments left out.
#[must_use]
pub fn depth(text: &str) -> i32 {
    depth_with(&Highlighter::new(Language::Hidl), text)
}

fn depth_with(highlighter: &Highlighter, text: &str) -> i32 {
    let result = highlighter.highlight(text);
    let mut depth = 0;
    for (index, line) in text.split('\n').enumerate() {
        let spans = result.line(index).unwrap_or(&[]);
        for (at, c) in line.char_indices() {
            let step = match c {
                '{' | '[' | '(' => 1,
                '}' | ']' | ')' => -1,
                _ => continue,
            };
            let inside = spans.iter().any(|span| {
                matches!(
                    span.kind,
                    SyntaxKind::Text | SyntaxKind::Comment | SyntaxKind::Escape
                ) && span.start <= at
                    && at < span.end()
            });
            if !inside {
                depth += step;
            }
        }
    }
    depth
}

fn colour_of(span: &SyntaxSpan) -> Option<&'static str> {
    match span.kind {
        SyntaxKind::Keyword | SyntaxKind::Control => Some("35"),
        SyntaxKind::Number => Some("33"),
        SyntaxKind::Text | SyntaxKind::Escape => Some("32"),
        SyntaxKind::Constant | SyntaxKind::NamedConstant => Some("34"),
        SyntaxKind::Comment => Some("90"),
        SyntaxKind::Directive => Some("95"),
        SyntaxKind::Call | SyntaxKind::Method => Some("36"),
        _ => None,
    }
}

/// A text coloured by the language's highlighter in the terminal's colours, the keywords magenta, texts green and the rest.
#[must_use]
pub fn coloured(text: &str) -> String {
    coloured_with(&Highlighter::new(Language::Hidl), text)
}

fn coloured_with(highlighter: &Highlighter, text: &str) -> String {
    let result = highlighter.highlight(text);
    let mut coloured = String::with_capacity(text.len() + 16);
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            coloured.push('\n');
        }
        let spans = result.line(index).unwrap_or(&[]);
        let mut at = 0;
        for span in spans {
            let end = span.end();
            let (Some(before), Some(piece)) =
                (line.get(at..span.start.max(at)), line.get(span.start..end))
            else {
                continue;
            };
            if span.start < at {
                continue;
            }
            coloured.push_str(before);
            match colour_of(span) {
                Some(code) => {
                    coloured.push_str("\u{1b}[");
                    coloured.push_str(code);
                    coloured.push('m');
                    coloured.push_str(piece);
                    coloured.push_str("\u{1b}[39m");
                }
                None => coloured.push_str(piece),
            }
            at = end;
        }
        coloured.push_str(line.get(at..).unwrap_or(""));
    }
    coloured
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::{ProgramOutput, TerminalProgram};

    fn run(repl: &mut HidlRepl, text: &str) -> String {
        let mut out = ProgramOutput::new();
        repl.input(text.as_bytes(), &mut out);
        String::from_utf8(out.take_bytes()).unwrap()
    }

    fn started() -> HidlRepl {
        let mut repl = hidl_repl();
        repl.attach(&mut ProgramOutput::new(), 80, 24);
        repl
    }

    #[test]
    fn a_line_is_run_and_its_value_written_under_it() {
        let mut repl = started();
        run(&mut repl, "let a = 20\r");
        let shown = run(&mut repl, "a + 1\r");
        assert!(shown.contains("21"), "{shown:?}");
    }

    #[test]
    fn print_is_written_and_errors_are_red() {
        let mut repl = started();
        let shown = run(&mut repl, "print(\"hello\")\r");
        assert!(shown.contains("hello"), "{shown:?}");
        let shown = run(&mut repl, "let = 1\r");
        assert!(shown.contains("\u{1b}[31m"), "{shown:?}");
    }

    #[test]
    fn an_open_bracket_waits_for_the_rest() {
        assert_eq!(depth("f(1,"), 1);
        assert_eq!(depth("let s = \"(\""), 0);
        assert_eq!(depth("{ a: [1, 2] }"), 0);
        let mut repl = started();
        run(&mut repl, "let list = [1,\r");
        assert!(!repl.host().pending.is_empty());
        let shown = run(&mut repl, "2]\r");
        assert!(repl.host().pending.is_empty(), "{shown:?}");
        assert!(run(&mut repl, "list\r").contains('2'));
    }

    #[test]
    fn exit_ends_the_program() {
        let mut repl = started();
        let mut out = ProgramOutput::new();
        repl.input(b"exit\r", &mut out);
        assert_eq!(out.take_exit(), Some(0));
        assert!(!repl.is_running());
    }

    #[test]
    fn names_complete_after_the_caret() {
        let mut repl = started();
        run(&mut repl, "let counter = 1\r");
        assert_eq!(repl.host_mut().complete("coun").as_deref(), Some("ter"));
        assert_eq!(repl.host_mut().complete("ret").as_deref(), Some("urn"));
    }

    #[test]
    fn colours_keep_the_text() {
        let text = "let a = \"x\" // note";
        let shown = coloured(text);
        let plain: String = {
            let mut skip = false;
            shown
                .chars()
                .filter(|c| {
                    if *c == '\u{1b}' {
                        skip = true;
                    }
                    let keep = !skip;
                    if skip && c.is_alphabetic() {
                        skip = false;
                    }
                    keep
                })
                .collect()
        };
        assert_eq!(plain, text);
        assert!(shown.contains("\u{1b}[35m"));
    }

    fn run_bytes(repl: &mut HidlRepl, bytes: &[u8]) -> String {
        let mut out = ProgramOutput::new();
        repl.input(bytes, &mut out);
        String::from_utf8(out.take_bytes()).unwrap()
    }

    #[test]
    fn the_repl_colours_hidl_with_the_terminal_colours() {
        let shown = coloured("let a = \"text\"; // note");
        assert!(shown.contains("\u{1b}[35mlet"), "{shown:?}");
        assert!(shown.contains("\u{1b}[32m"), "{shown:?}");
        assert!(shown.contains("\u{1b}[90m// note"), "{shown:?}");
        assert_eq!(depth("{ a: [1, 2] }"), 0);
        assert_eq!(depth("{ a: [1, "), 2);
        assert_eq!(depth("\"{ not a brace\""), 0);
    }

    #[test]
    fn the_prompt_is_drawn_and_a_line_is_echoed_coloured_before_its_value() {
        let mut repl = hidl_repl();
        let mut out = ProgramOutput::new();
        repl.attach(&mut out, 80, 24);
        let first = String::from_utf8(out.take_bytes()).unwrap();
        assert!(first.contains("HIDL, the language of Horizon"), "{first:?}");
        assert!(
            first.contains("\u{1b}[36mhidl\u{1b}[0m \u{1b}[35m>\u{1b}[0m "),
            "{first:?}"
        );

        let shown = run(&mut repl, "let x = 20 + 1\r");
        assert!(shown.contains("\u{1b}[35mlet\u{1b}[39m"), "{shown:?}");
        let shown = run(&mut repl, "x * 2\r");
        assert!(shown.contains("\r\n"), "{shown:?}");
        assert!(shown.contains("42"), "{shown:?}");
    }

    #[test]
    fn an_open_bracket_asks_for_more_with_dots_and_the_closing_one_runs_it() {
        let mut repl = started();
        let shown = run(&mut repl, "nonsense(\r");
        assert!(shown.contains("..."), "{shown:?}");
        let shown = run(&mut repl, ")\r");
        assert!(shown.contains("nonsense"), "{shown:?}");
        assert!(repl.host().pending.is_empty());
    }

    #[test]
    fn control_c_gives_up_a_statement_that_waits_for_its_bracket() {
        let mut repl = started();
        run(&mut repl, "let list = [1,\r");
        assert!(!repl.host().pending.is_empty());
        run(&mut repl, "2");
        let shown = run(&mut repl, "\u{3}");
        assert!(shown.contains("2^C"), "{shown:?}");
        assert!(repl.host().pending.is_empty());
        assert!(
            shown.ends_with("\u{1b}[7C"),
            "the usual prompt is back: {shown:?}"
        );
        assert!(repl.line().is_empty());
        // And the next line runs on its own, not after the half of a statement
        assert!(run(&mut repl, "1 + 1\r").contains('2'));
        assert!(repl.is_running());
    }

    #[test]
    fn the_names_it_knows_are_completed_dim_and_tab_takes_them() {
        let mut repl = started();
        run(&mut repl, "let fighter_speed = 3\r");
        let shown = run(&mut repl, "figh");
        assert!(shown.contains("\u{1b}[2mter_speed\u{1b}[0m"), "{shown:?}");
        assert_eq!(repl.suggestion(), Some("ter_speed"));
        let shown = run(&mut repl, "\t\r");
        assert!(shown.contains('3'), "{shown:?}");
    }

    #[test]
    fn keys_cut_between_reads_still_edit_the_line() {
        let mut repl = started();
        // A character cut between its bytes, an arrow cut after its escape, and a delete cut before its tilde
        let typed = "let s = \"é\"1";
        let cut = "let s = \"".len() + 1;
        run_bytes(&mut repl, &typed.as_bytes()[..cut]);
        run_bytes(&mut repl, &typed.as_bytes()[cut..]);
        assert_eq!(repl.line(), typed);
        run_bytes(&mut repl, b"\x1b");
        run_bytes(&mut repl, b"[D\x1b[3");
        assert_eq!(repl.caret(), typed.chars().count() - 1);
        run_bytes(&mut repl, b"~");
        assert_eq!(repl.line(), "let s = \"é\"");
        run_bytes(&mut repl, b"\r");
        assert!(run(&mut repl, "s\r").contains('é'));
    }

    #[test]
    fn exit_ends_the_program_cleanly_whatever_follows_it() {
        let mut repl = started();
        let mut out = ProgramOutput::new();
        repl.input(b"exit\rlet a = 1\r", &mut out);
        assert!(!repl.is_running());
        assert_eq!(out.take_exit(), Some(0));
        let bytes = String::from_utf8(out.take_bytes()).unwrap();
        assert!(
            !bytes.contains("let a"),
            "nothing after exit is read: {bytes:?}"
        );
        // A later read does nothing
        assert!(run(&mut repl, "x\r").is_empty());
    }
}
