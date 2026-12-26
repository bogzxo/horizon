//! Programs that run inside a terminal pane without a process behind them, a prompt or a text
//! interface of the application's own. A program is to the pane what a shell behind a pty is. It is handed the bytes a key sends (the arrows as
//! `ESC [ A`, Return as a carriage return, as a shell would get them) and writes bytes back for the pane's emulator,
//! colours, cursor moves and all, so selection, scrollback and the theme work on it as they do on a shell.
//!
//! Nothing here starts a thread or a process. The pane that was handed a program calls it on its own thread.
//!
//! [`LineProgram`] is the line a shell reads (a prompt, a caret, history, a completion shown dim after the caret), over
//! a [`LineHost`] that decides what a line does. The reading of the bytes ([`LineInput`], which keys they are, across
//! reads that cut a character or a sequence anywhere) and the editing and drawing of the line are separate pieces
//! the standalone [`LineEditor`](crate::features::LineEditor) shares with it.

mod line_input;

pub(crate) mod line_core;

pub use line_input::{ESCAPE_WAIT, LineInput, LineKey};

use line_core::{HistoryNav, HistoryView, LineCore, LineEnv, LineEvent, push_crlf};

/// The most a program may write in one call, so one that never stops can't fill the memory. The rest is dropped.
pub const MOST_OUTPUT: usize = 8 * 1024 * 1024;

/// The most lines a [`LineProgram`] remembers.
pub const HISTORY_LIMIT: usize = 1000;

/// What a program writes to its pane in one call, and the code it ended with if it did.
#[derive(Debug, Default)]
pub struct ProgramOutput {
    bytes: Vec<u8>,
    exit: Option<i32>,
    truncated: bool,
}

impl ProgramOutput {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes bytes to the screen as they are.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        let room = MOST_OUTPUT.saturating_sub(self.bytes.len());
        if bytes.len() > room {
            self.truncated = true;
        }
        self.bytes
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    /// Writes text to the screen as it is, escape sequences and all.
    pub fn write(&mut self, text: &str) {
        self.write_bytes(text.as_bytes());
    }

    /// Ends the program with a code, which ends its pane the way a shell ending does.
    pub fn exit(&mut self, code: i32) {
        self.exit = Some(code);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty() && self.exit.is_none()
    }

    /// Whether something was dropped for [`MOST_OUTPUT`].
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// What was written, leaving the output empty.
    pub fn take_bytes(&mut self) -> Vec<u8> {
        self.truncated = false;
        std::mem::take(&mut self.bytes)
    }

    /// The code the program ended with, once.
    pub fn take_exit(&mut self) -> Option<i32> {
        self.exit.take()
    }
}

/// A program in a pane, which the pane calls on its own thread.
pub trait TerminalProgram {
    /// What a tab running it is called.
    fn name(&self) -> &str;

    /// The program is in a pane now, of this many cells. Write the first of it.
    fn attach(&mut self, out: &mut ProgramOutput, columns: usize, rows: usize);

    /// What a key or a paste sent.
    fn input(&mut self, bytes: &[u8], out: &mut ProgramOutput);

    /// The pane has so many cells now.
    fn resize(&mut self, columns: usize, rows: usize, out: &mut ProgramOutput);

    /// Every tick, for a program with something to do over time.
    fn update(&mut self, _dt: f32, _out: &mut ProgramOutput) {}

    /// Whether it is still going. A program that ends writes an exit code with [`ProgramOutput::exit`].
    fn is_running(&self) -> bool;
}

/// What a [`LineHost`] writes while it handles a line, shown above the line being typed.
#[derive(Debug, Default)]
pub struct LineWriter {
    text: String,
    exit: Option<i32>,
}

impl LineWriter {
    /// Writes text, newlines and all.
    pub fn write(&mut self, text: &str) {
        self.text.push_str("\r\u{1b}[K");
        push_crlf(&mut self.text, text);
    }

    /// Ends the program with a code.
    pub fn exit(&mut self, code: i32) {
        self.exit = Some(code);
    }
}

/// What a line editor asks of the program that owns it.
pub trait LineHost {
    /// What a tab running it is called.
    fn name(&self) -> &str {
        "line editor"
    }

    /// The first thing written, before the first prompt.
    fn greeting(&self) -> String {
        String::new()
    }

    /// What is written before the line, with any colours it wants (`ESC [ 36 m` and so on). Asked at every redraw.
    fn prompt(&self) -> String {
        "> ".to_owned()
    }

    /// A line was given. Write what is to be said, the prompt comes after.
    fn line(&mut self, given: &str, out: &mut LineWriter);

    /// The line was given up with control and C, before the prompt is drawn again. A host that holds a half-typed
    /// statement lets go of it here.
    fn interrupted(&mut self) {}

    /// What would complete the text before the caret, the part to add after it, `None` for nothing. Asked each time
    /// the line changes, so keep it quick.
    fn complete(&mut self, _text: &str) -> Option<String> {
        None
    }

    /// The text coloured, `None` for plain.
    fn colour(&self, _text: &str) -> Option<String> {
        None
    }

    /// Every tick, for a host that says something over time.
    fn update(&mut self, _dt: f32, _out: &mut LineWriter) {}
}

/// The host as the line asks it things.
struct HostEnv<'a, H: LineHost>(&'a mut H);

impl<H: LineHost> LineEnv for HostEnv<'_, H> {
    fn prompt(&self) -> String {
        self.0.prompt()
    }

    fn complete(&mut self, text: &str) -> Option<String> {
        self.0.complete(text)
    }

    fn colour(&mut self, text: &str) -> Option<String> {
        self.0.colour(text)
    }
}

/// A line read the way a shell reads one: a prompt, a caret moved by the arrows, Home and End and by words with
/// control, Backspace and Delete, control with U to clear what is before the caret, control with W for a word, control
/// with C to give the line up, control with L to clear the screen, history on Up and Down, and a completion the host
/// works out shown dim after the caret, which Tab or Right at the end takes. Return hands the line to the host, which
/// writes what it has to say, and the prompt comes again.
pub struct LineProgram<H: LineHost> {
    host: H,
    core: LineCore,
    input: LineInput,
    history: Vec<String>,
    nav: HistoryNav,
    running: bool,
    attached: bool,
}

impl<H: LineHost> LineProgram<H> {
    #[must_use]
    pub fn new(host: H) -> Self {
        Self {
            host,
            core: LineCore::new(80),
            input: LineInput::new(),
            history: Vec::new(),
            nav: HistoryNav::default(),
            running: true,
            attached: false,
        }
    }

    #[must_use]
    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// The lines given before, the newest last.
    #[must_use]
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Puts lines the host kept from an earlier run into the history, the newest last. The program reads and writes no
    /// file, where they are kept is the host's.
    pub fn set_history(&mut self, lines: impl IntoIterator<Item = String>) {
        self.history.clear();
        self.nav.reset();
        for line in lines {
            self.remember(&line);
        }
    }

    /// The line as it is so far.
    #[must_use]
    pub fn line(&self) -> String {
        self.core.text().to_owned()
    }

    /// Where the caret is in the line, in characters.
    #[must_use]
    pub fn caret(&self) -> usize {
        self.core.caret_chars()
    }

    /// The completion shown dim after the caret, as of the last time the line was drawn.
    #[must_use]
    pub fn suggestion(&self) -> Option<&str> {
        self.core.suggestion()
    }

    /// Writes text above the line, newlines and all, the line drawn again under it.
    pub fn write(&mut self, text: &str, out: &mut ProgramOutput) {
        if !self.attached {
            return;
        }
        let shown = self.core.write_above(text, &mut HostEnv(&mut self.host));
        out.write(&shown);
    }

    /// Ends the program with a code.
    pub fn exit(&mut self, code: i32, out: &mut ProgramOutput) {
        self.running = false;
        out.exit(code);
    }

    /// A line is kept once, as the history keeps one: trimmed, never blank, not the same as the one before it.
    fn remember(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() || self.history.last().is_some_and(|last| last == line) {
            return;
        }
        self.history.push(line.to_owned());
        if self.history.len() > HISTORY_LIMIT {
            let extra = self.history.len() - HISTORY_LIMIT;
            self.history.drain(..extra);
        }
    }

    fn take_key(&mut self, key: LineKey, out: &mut ProgramOutput) {
        let mut events = Vec::new();
        {
            let mut view = HistoryView {
                entries: &self.history,
                nav: &mut self.nav,
            };
            self.core
                .key(key, &mut HostEnv(&mut self.host), &mut view, &mut events);
        }
        for event in events {
            match event {
                LineEvent::Draw(text) => out.write(&text),
                LineEvent::Submit(given) => self.submitted(&given, out),
                LineEvent::Interrupted => {
                    self.host.interrupted();
                    self.redraw(out);
                }
            }
        }
    }

    /// A line was given, and is on the screen. The host answers, and the prompt comes after.
    fn submitted(&mut self, given: &str, out: &mut ProgramOutput) {
        self.remember(given);

        let mut writer = LineWriter::default();
        self.host.line(given, &mut writer);
        out.write(&writer.text);
        if let Some(code) = writer.exit {
            self.exit(code, out);
        }
        if self.running {
            self.redraw(out);
        }
    }

    /// The prompt and the line drawn again where the cursor's row is, the caret put where it is in the line.
    pub fn redraw(&mut self, out: &mut ProgramOutput) {
        if !self.attached || !self.running {
            return;
        }
        let drawn = self.core.redraw(&mut HostEnv(&mut self.host));
        out.write(&drawn);
    }
}

/// How many cells a text takes, its escape sequences taking none, wide characters two and the marks that combine none.
#[must_use]
pub fn visible_length(text: &str) -> usize {
    line_core::visible_width(text)
}

impl<H: LineHost> TerminalProgram for LineProgram<H> {
    fn name(&self) -> &str {
        self.host.name()
    }

    fn attach(&mut self, out: &mut ProgramOutput, columns: usize, _rows: usize) {
        self.attached = true;
        self.core.set_columns(columns);
        let greeting = self.host.greeting();
        if !greeting.is_empty() {
            let mut shown = String::new();
            push_crlf(&mut shown, &greeting);
            if !shown.ends_with("\r\n") {
                shown.push_str("\r\n");
            }
            out.write(&shown);
        }
        self.redraw(out);
    }

    fn input(&mut self, bytes: &[u8], out: &mut ProgramOutput) {
        if !self.running {
            return;
        }
        for key in self.input.read(bytes) {
            if !self.running {
                break;
            }
            self.take_key(key, out);
        }
    }

    fn resize(&mut self, columns: usize, _rows: usize, out: &mut ProgramOutput) {
        self.core.set_columns(columns);
        self.redraw(out);
    }

    fn update(&mut self, dt: f32, out: &mut ProgramOutput) {
        self.input.tick(dt);
        let mut writer = LineWriter::default();
        self.host.update(dt, &mut writer);
        if !writer.text.is_empty() {
            out.write(&writer.text);
            self.redraw(out);
        }
        if let Some(code) = writer.exit {
            self.exit(code, out);
        }
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Echo {
        lines: Vec<String>,
        interrupts: usize,
    }

    impl LineHost for Echo {
        fn line(&mut self, given: &str, out: &mut LineWriter) {
            self.lines.push(given.to_owned());
            if given == "quit" {
                out.exit(3);
            } else {
                out.write(&format!("you said {given}\n"));
            }
        }

        fn interrupted(&mut self) {
            self.interrupts += 1;
        }

        fn complete(&mut self, text: &str) -> Option<String> {
            (text == "he").then(|| "llo".to_owned())
        }
    }

    fn typed(program: &mut LineProgram<Echo>, text: &str) -> String {
        let mut out = ProgramOutput::new();
        program.input(text.as_bytes(), &mut out);
        String::from_utf8(out.take_bytes()).unwrap()
    }

    fn started() -> LineProgram<Echo> {
        let mut program = LineProgram::new(Echo::default());
        let mut out = ProgramOutput::new();
        program.attach(&mut out, 40, 10);
        program
    }

    #[test]
    fn a_line_goes_to_the_host_and_its_answer_is_written() {
        let mut program = started();
        let shown = typed(&mut program, "hi\r");
        assert_eq!(program.host().lines, ["hi"]);
        assert!(shown.contains("you said hi\r\n"));
        assert!(program.line().is_empty());
    }

    #[test]
    fn the_arrows_bring_back_the_lines_given() {
        let mut program = started();
        typed(&mut program, "one\r");
        typed(&mut program, "two\r");
        typed(&mut program, "\u{1b}[A");
        assert_eq!(program.line(), "two");
        typed(&mut program, "\u{1b}[A");
        assert_eq!(program.line(), "one");
        typed(&mut program, "\u{1b}[B\u{1b}[B");
        assert_eq!(program.line(), "");
    }

    #[test]
    fn editing_keys_move_the_caret_and_remove_text() {
        let mut program = started();
        typed(&mut program, "foo.bar baz");
        typed(&mut program, "\u{17}");
        assert_eq!(program.line(), "foo.bar ");
        typed(&mut program, "\u{1b}[D\u{7f}");
        assert_eq!(program.line(), "foo.ba ");
        typed(&mut program, "\u{15}");
        assert_eq!(program.line(), " ");
        assert_eq!(program.caret(), 0);
    }

    #[test]
    fn tab_takes_the_completion() {
        let mut program = started();
        typed(&mut program, "he");
        typed(&mut program, "\t");
        assert_eq!(program.line(), "hello");
    }

    #[test]
    fn a_character_split_across_reads_is_whole() {
        let mut program = started();
        let bytes = "é".as_bytes();
        typed(&mut program, "");
        let mut out = ProgramOutput::new();
        program.input(&bytes[..1], &mut out);
        program.input(&bytes[1..], &mut out);
        assert_eq!(program.line(), "é");
    }

    #[test]
    fn the_host_can_end_the_program() {
        let mut program = started();
        let mut out = ProgramOutput::new();
        program.input(b"quit\r", &mut out);
        assert!(!program.is_running());
        assert_eq!(out.take_exit(), Some(3));
    }

    #[test]
    fn output_past_the_limit_is_dropped() {
        let mut out = ProgramOutput::new();
        out.write_bytes(&vec![b'x'; MOST_OUTPUT]);
        out.write("more");
        assert!(out.truncated());
        assert_eq!(out.take_bytes().len(), MOST_OUTPUT);
    }

    #[test]
    fn a_sequence_cut_between_reads_edits_the_line_as_if_whole() {
        let mut program = started();
        typed(&mut program, "git commit --amend");
        // Control and the left arrow, cut after the escape, after the bracket and in the middle of the parameters,
        // three word moves back from the end to the start
        for cut in [1, 2, 4] {
            let whole = "\u{1b}[1;5D";
            let mut out = ProgramOutput::new();
            program.input(&whole.as_bytes()[..cut], &mut out);
            assert!(program.caret() > 0);
            program.input(&whole.as_bytes()[cut..], &mut out);
        }
        assert_eq!(program.caret(), 0);
        typed(&mut program, "\u{1b}[1;5C\u{1b}[1;5C");
        assert_eq!(program.caret(), 10);
        typed(&mut program, "\u{17}");
        assert_eq!(program.line(), "git  --amend");
    }

    #[test]
    fn the_line_is_drawn_after_the_prompt_with_the_caret_where_it_is() {
        let mut program = started();
        let shown = typed(&mut program, "hello");
        assert!(
            shown.ends_with("\r> hello\u{1b}[0m\u{1b}[K\r\u{1b}[7C"),
            "{shown:?}"
        );
        let shown = typed(&mut program, "\u{1b}[D");
        assert!(shown.ends_with("\u{1b}[6C"), "{shown:?}");
    }

    #[test]
    fn a_completion_is_drawn_dim_and_taken_with_tab_or_the_right_arrow() {
        let mut program = started();
        let shown = typed(&mut program, "he");
        assert!(shown.contains("\u{1b}[2mllo\u{1b}[0m"), "{shown:?}");
        assert_eq!(program.suggestion(), Some("llo"));
        assert!(shown.ends_with("\u{1b}[4C"), "{shown:?}");
        typed(&mut program, "\u{1b}[C");
        assert_eq!(program.line(), "hello");
        assert_eq!(program.suggestion(), None);
    }

    #[test]
    fn control_c_gives_the_line_up_with_its_mark_and_tells_the_host() {
        let mut program = started();
        typed(&mut program, "ab");
        let shown = typed(&mut program, "\u{3}");
        assert!(shown.contains("> ab^C\r\n"), "{shown:?}");
        assert!(
            shown.ends_with("\r> \u{1b}[0m\u{1b}[K\r\u{1b}[2C"),
            "{shown:?}"
        );
        assert_eq!(program.line(), "");
        assert_eq!(program.host().interrupts, 1);
        assert!(program.host().lines.is_empty());
        assert!(program.is_running());
    }

    #[test]
    fn a_line_is_kept_once_and_trimmed_and_blank_ones_not_at_all() {
        let mut program = started();
        typed(&mut program, "  one \r\r   \rone\rtwo\r");
        assert_eq!(program.history(), ["one", "two"]);
        program.set_history([
            "a".to_owned(),
            "a".to_owned(),
            String::new(),
            "b".to_owned(),
        ]);
        assert_eq!(program.history(), ["a", "b"]);
    }

    #[test]
    fn a_line_wider_than_the_pane_shows_its_end_and_a_resize_draws_it_again() {
        let mut program = started();
        let shown = typed(&mut program, &format!("{}END", "x".repeat(100)));
        // The last drawing: 40 columns, a prompt of 2, room for 37 cells
        let last = shown.rsplit('\r').nth(1).unwrap_or_default().to_owned();
        assert!(last.ends_with("END\u{1b}[0m\u{1b}[K"), "{last:?}");
        assert!(visible_length(&last) <= 40);
        let mut out = ProgramOutput::new();
        program.resize(20, 5, &mut out);
        let again = String::from_utf8(out.take_bytes()).unwrap();
        assert!(again.contains("END"), "{again:?}");
    }

    #[test]
    fn what_a_program_writes_goes_above_the_line_being_typed() {
        let mut program = started();
        typed(&mut program, "ab");
        let mut out = ProgramOutput::new();
        program.write("tick\nnext", &mut out);
        let shown = String::from_utf8(out.take_bytes()).unwrap();
        assert!(shown.starts_with("\r\u{1b}[Ktick\r\nnext\r"), "{shown:?}");
        assert!(shown.contains("> ab"), "{shown:?}");
    }

    #[test]
    fn a_lone_escape_does_not_swallow_the_key_after_it() {
        let mut program = started();
        typed(&mut program, "\u{1b}");
        let mut out = ProgramOutput::new();
        program.update(0.5, &mut out);
        typed(&mut program, "x");
        assert_eq!(program.line(), "x");
    }

    #[test]
    fn escapes_and_wide_characters_are_counted_in_cells() {
        assert_eq!(visible_length("\u{1b}[36mhidl\u{1b}[0m > "), 7);
        assert_eq!(visible_length("日本"), 4);
    }
}
