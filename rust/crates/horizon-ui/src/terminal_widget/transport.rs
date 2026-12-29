//! The pane's link to a shell: what it types and how it resizes go out through a
//! [`TerminalTransport`], what the shell writes comes in through the bridge the transport shares.
//!
//! Three ways to attach, all of `horizon_terminal::host`:
//! - [`TerminalWidget::attach_bridge`]: an [`InMemoryTerminalBridge`], the host side of which drains
//!   the input and the resizes and pushes the output and the events (a web host's callbacks).
//! - [`TerminalWidget::attach_process`]: a [`PtyTerminalProcess`], polled every tick so its input and
//!   resizes reach the pty, its output and exit read back. The process is spawned by the caller.
//! - [`TerminalWidget::attach_transport`]: any send-side transport; the caller feeds the output with
//!   [`TerminalWidget::feed`].
//!
//! A fourth, [`TerminalWidget::attach_program`], runs a [`TerminalProgram`] (a prompt or a text interface
//! of the application's own) on the pane's own thread, with no process behind it. Nothing is started by the pane: the
//! caller makes the program and hands it over.

#[cfg(not(target_arch = "wasm32"))]
use horizon_terminal::host::{PtyTerminalProcess, TerminalProcessConfig};
use horizon_terminal::host::{InMemoryTerminalBridge, TerminalEvent, TerminalTransport};
use horizon_terminal::program::{ProgramOutput, TerminalProgram};
use std::time::Duration;

use super::{Action, EventCtx, TerminalWidget};

/// Action emitted when the program behind the transport ended.
pub const ACTION_EXIT: &str = "terminal.exit";
/// Action emitted when the transport failed to carry input or a resize, or reported an error.
pub const ACTION_TRANSPORT_ERROR: &str = "terminal.transport_error";

/// The most output read from the bridge in one tick, so a program that never stops writing can't
/// hold the frame; the rest waits for the next tick.
const OUTPUT_BUDGET: usize = 256 * 1024;

/// The longest that output is read in one tick. The bytes alone don't say how long it takes, 256 KB were 150 ms on a busy
/// computer, and a frame with input has two ticks.
const OUTPUT_TIME: Duration = Duration::from_millis(3);

/// So much is read in every tick, however long it takes, so that no output waits forever.
const OUTPUT_LEAST: usize = 4 * 1024;

/// How much is read before the clock is looked at again.
const OUTPUT_PIECE: usize = 2 * 1024;

/// How long a new size can take to its program in seconds. It goes another way than what is typed, which can be there first.
const SIZE_ARRIVES: f32 = 0.25;

/// What is lost in place of a letter. To a shell at its prompt it is Ctrl+Space, which sets a mark that nobody sees.
const TO_LOSE: &[u8] = b"\0";

/// Whether this is a shell of Git for Windows, MSYS2 or Cygwin. The library below them often loses the first key after their
/// console got another size, however long after it that is pressed, so that `true` ran as `rue`. The bash in the folder of
/// Windows belongs to Linux and loses nothing.
pub(super) fn loses_a_letter(command: &str) -> bool {
    let command = command.to_lowercase().replace('/', "\\");
    let program = command.split(".exe").next().unwrap_or_default();
    let name = program.rsplit('\\').next().unwrap_or_default();
    cfg!(windows) && matches!(name, "bash" | "zsh") && !program.contains("\\system32\\")
}

pub(super) struct Link {
    transport: Option<Box<dyn TerminalTransport>>,
    bridge: Option<InMemoryTerminalBridge>,
    #[cfg(not(target_arch = "wasm32"))]
    process: Option<PtyTerminalProcess>,
    /// A program run by the pane itself, in place of a transport.
    program: Option<Box<dyn TerminalProgram>>,
    /// The code a program ended with that the next tick says so for.
    program_exit: Option<i32>,
    error: Option<String>,
    failed: bool,
    on_error: Option<Box<dyn FnMut(&str)>>,
    on_exit: Option<Box<dyn FnMut(Option<i32>)>>,
    /// Output held back while the program draws a frame it asked to be shown whole, with how long.
    held: Vec<Vec<u8>>,
    sync_prefix: usize,
    held_bytes: usize,
    held_for: f32,
    /// Output taken from the bridge that a tick had no time for, with how much of it was read.
    unread: Option<(Vec<u8>, usize)>,
    output_time: Duration,
    /// How long ago the program got a new size, until something was typed at its prompt after that.
    sized: Option<f32>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            transport: None,
            bridge: None,
            #[cfg(not(target_arch = "wasm32"))]
            process: None,
            program: None,
            program_exit: None,
            error: None,
            failed: false,
            on_error: None,
            on_exit: None,
            held: Vec::new(),
            sync_prefix: 0,
            held_bytes: 0,
            held_for: 0.0,
            unread: None,
            output_time: OUTPUT_TIME,
            sized: None,
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(transport) = self.transport.as_mut() {
            let _ = transport.close();
        }
    }
}
impl Link {
    pub(super) fn discard_frame(&mut self) {
        self.held.clear();
        self.held_for = 0.;
        self.sync_prefix = 0;
        self.held_bytes = 0;
    }

    fn clear(&mut self) {
        self.transport = None;
        self.bridge = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.process = None;
        }
        self.program = None;
        self.program_exit = None;
        self.error = None;
        self.failed = false;
        self.unread = None;
        self.discard_frame();
    }
}

/// The mark that ends a frame held whole, `CSI ? 2026 l`.
const SYNC_END: &[u8] = b"\x1b[?2026l";

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
// A PTY read may split either marker at any byte, including after ESC.
fn through_marker(prefix: &mut usize, chunk: &[u8], marker: &[u8]) -> Option<usize> {
    for (i, &byte) in chunk.iter().enumerate() {
        if byte == marker[*prefix] {
            *prefix += 1;
            if *prefix == marker.len() {
                *prefix = 0;
                return Some(i + 1);
            }
        } else {
            *prefix = usize::from(byte == marker[0]);
        }
    }
    None
}

impl TerminalWidget {
    /// Attaches a send-side transport: typed bytes and resizes go to it. The output of the program
    /// is the caller's to [`feed`](Self::feed). Sends the pane's current size at once.
    pub fn attach_transport(&mut self, transport: Box<dyn TerminalTransport>) {
        self.close_transport();
        self.clear_ended();
        self.link.transport = Some(transport);
        self.sync_transport_size();
    }

    /// Runs a program in the pane, with no process behind it: typed bytes and resizes go to it, what it writes is
    /// shown, and when it ends the pane says so as a shell ending does ([`ACTION_EXIT`], the exit callback). It is
    /// called on the pane's thread, at its attachment, on every input and resize, and once a tick.
    pub fn attach_program(&mut self, program: Box<dyn TerminalProgram>) {
        self.close_transport();
        self.clear_ended();
        let (columns, rows) = (self.source.columns(), self.source.rows());
        let mut program = program;
        let mut out = ProgramOutput::new();
        program.attach(&mut out, columns, rows);
        self.link.program = Some(program);
        self.show_program_output(&mut out);
    }

    /// Lets go of the program the pane runs, which is returned.
    pub fn detach_program(&mut self) -> Option<Box<dyn TerminalProgram>> {
        self.link.program_exit = None;
        self.link.program.take()
    }

    /// Whether the pane runs a program of its own.
    #[must_use]
    pub fn program_attached(&self) -> bool {
        self.link.program.is_some()
    }

    /// What a program wrote to the screen, and its end if it ended.
    fn show_program_output(&mut self, out: &mut ProgramOutput) {
        let bytes = out.take_bytes();
        if !bytes.is_empty() {
            self.feed(&bytes);
        }
        if let Some(code) = out.take_exit() {
            self.link.program_exit = Some(code);
        }
    }

    /// Attaches the pane to an in-memory bridge: typed bytes and resizes go into it, and its output
    /// and events are read every tick.
    pub fn attach_bridge(&mut self, bridge: InMemoryTerminalBridge) {
        self.close_transport();
        self.clear_ended();
        self.link.transport = Some(Box::new(bridge.clone()));
        self.link.bridge = Some(bridge);
        self.sync_transport_size();
    }

    /// Attaches the pane to a running pty process. It is polled every tick, which forwards the input
    /// and the resizes to the pty, and what it writes and its exit are read back.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach_process(&mut self, process: PtyTerminalProcess) {
        self.close_transport();
        self.clear_ended();
        let bridge = process.bridge();
        self.link.transport = Some(Box::new(bridge.clone()));
        self.link.bridge = Some(bridge);
        self.link.process = Some(process);
        self.sync_transport_size();
    }

    /// Starts a native shell in the size of the pane, and returns at once. One that can't be started says so on the screen
    /// and through [`ACTION_TRANSPORT_ERROR`], and ends.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn spawn_process(&mut self, config: TerminalProcessConfig) {
        let command = config.command.clone();
        let folder = config.cwd.as_deref().map(|p| p.to_string_lossy().into_owned());
        self.spawn_process_by(&command, folder.as_deref(), move |_| Ok(config));
    }

    /// The same for a program that is only worked out on the thread that starts it, see
    /// [`PtyTerminalProcess::spawn_by`]. `command` and `folder` are what the pane says of it until then.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn spawn_process_by(
        &mut self,
        command: &str,
        folder: Option<&str>,
        make: impl FnOnce(&InMemoryTerminalBridge) -> std::io::Result<TerminalProcessConfig>
        + Send
        + 'static,
    ) {
        let cols = self.source.columns().clamp(2, u16::MAX as usize) as u16;
        let rows = self.source.rows().clamp(1, u16::MAX as usize) as u16;
        let cursor = self.source.cursor();
        let cursor = (cursor.y, cursor.x);
        let process = PtyTerminalProcess::spawn_by(move |bridge| {
            let config = make(bridge)?;
            Ok(TerminalProcessConfig { cols, rows, cursor, ..config })
        });
        // A file dropped on the pane is quoted for the shell it started
        self.set_shell_command("", command);
        self.set_profile(None, folder);
        self.attach_process(process);
    }

    /// The shared transport endpoint, including the native PTY's event-loop wake callback.
    pub fn transport_bridge(&self) -> Option<&InMemoryTerminalBridge> {
        self.link.bridge.as_ref()
    }

    /// The process the pane is attached to, when it is one.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn process(&self) -> Option<&PtyTerminalProcess> {
        self.link.process.as_ref()
    }

    /// Lets go of the process the pane is attached to, which keeps running.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn detach_process(&mut self) -> Option<PtyTerminalProcess> {
        self.link.process.as_ref()?;
        self.feed_held();
        self.link.bridge = None;
        self.link.transport = None;
        self.link.process.take()
    }

    /// Return the input transport. Use detach_process to keep a PTY running.
    pub fn detach_transport(&mut self) -> Option<Box<dyn TerminalTransport>> {
        self.feed_held();
        self.link.bridge = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.link.process = None;
        }
        self.link.transport.take()
    }

    /// Closes the transport and shuts down the process behind it, then lets go of both.
    pub fn close_transport(&mut self) {
        if let Some(transport) = &mut self.link.transport {
            let _ = transport.close();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(process) = &self.link.process {
                process.shutdown();
            }
        }
        self.link.clear();
    }

    /// Whether a transport is attached.
    #[must_use]
    pub fn transport_attached(&self) -> bool {
        self.link.transport.is_some() || self.link.program.is_some()
    }

    /// The last thing the transport failed at, until an input goes through again.
    #[must_use]
    pub fn transport_error(&self) -> Option<&str> {
        self.link.error.as_deref()
    }

    /// Called with a message when the transport fails or reports an error.
    pub fn set_on_transport_error(&mut self, callback: impl FnMut(&str) + 'static) {
        self.link.on_error = Some(Box::new(callback));
    }

    /// Called with the exit code (`None` when it was killed) when the program behind the transport ends.
    pub fn set_on_exit(&mut self, callback: impl FnMut(Option<i32>) + 'static) {
        self.link.on_exit = Some(Box::new(callback));
    }

    fn fail(&mut self, message: String) {
        if let Some(callback) = &mut self.link.on_error {
            callback(&message);
        }
        self.link.error = Some(message);
        self.link.failed = true;
    }

    fn sync_transport_size(&mut self) {
        let (columns, rows) = (self.source.columns(), self.source.rows());
        self.resize_transport(columns, rows);
    }

    /// Tells the transport the new size in cells.
    pub(super) fn resize_transport(&mut self, columns: usize, rows: usize) {
        if let Some(mut program) = self.link.program.take() {
            let mut out = ProgramOutput::new();
            program.resize(columns, rows, &mut out);
            self.link.program = Some(program);
            self.show_program_output(&mut out);
            return;
        }
        let Some(transport) = &mut self.link.transport else {
            return;
        };
        self.link.sized = Some(0.0);
        let cols = u16::try_from(columns).unwrap_or(u16::MAX);
        let rows = u16::try_from(rows).unwrap_or(u16::MAX);
        if let Err(error) = transport.resize(cols, rows) {
            self.fail(format!("resize: {error}"));
        }
    }

    /// What goes in front of the first key after a new size, and of all that are typed while the size can still be on its way.
    /// Only a shell at its prompt gets it, since an editor could do something else with that key.
    fn key_to_lose(&mut self) -> &'static [u8] {
        let is_wanted = self.loses_a_letter() && self.source.marks_seen() && self.source.at_prompt();
        match self.link.sized {
            Some(ago) if is_wanted => {
                self.link.sized = Some(ago).filter(|ago| *ago < SIZE_ARRIVES);
                TO_LOSE
            }
            _ => &[],
        }
    }

    /// Sends typed bytes to the transport. False when none is attached.
    pub(super) fn send_to_transport(&mut self, bytes: &[u8]) -> bool {
        if let Some(mut program) = self.link.program.take() {
            let mut out = ProgramOutput::new();
            if program.is_running() {
                program.input(bytes, &mut out);
            }
            self.link.program = Some(program);
            self.show_program_output(&mut out);
            return true;
        }
        if bytes.contains(&b'\r') {
            self.note_enter();
        }
        let to_lose = self.key_to_lose();
        let Some(transport) = &mut self.link.transport else {
            return false;
        };
        match transport.send_input(&[to_lose, bytes].concat()) {
            Ok(()) => self.link.error = None,
            // The program has ended. The window says so already.
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(error) => self.fail(format!("input: {error}")),
        }
        true
    }

    /// Reads what the program wrote and what happened to it, once a tick, `dt` seconds after the last.
    pub(super) fn pump_transport(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.link.sized = self.link.sized.map(|ago| ago + dt);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let polled = self.link.process.as_ref().map(PtyTerminalProcess::poll);
            if let Some(Err(error)) = polled {
                self.fail(format!("process: {error}"));
            }
        }
        if self.link.failed {
            self.link.failed = false;
            ctx.emit(Action::Custom(ACTION_TRANSPORT_ERROR.to_owned()));
        }
        self.pump_program(ctx, dt);
        let Some(bridge) = self.link.bridge.clone() else {
            return;
        };

        let mut read = self.read_output(&bridge);
        if !self.link.held.is_empty() {
            self.link.held_for += dt;
            if self.link.held_for >= super::SYNC_MOST || !self.source.synchronized_output() {
                self.feed_held();
                read += 1;
            } else {
                ctx.redraw_after(super::SYNC_MOST - self.link.held_for);
            }
        }
        if read > 0 {
            ctx.redraw();
        }

        for event in bridge.drain_events() {
            match event {
                TerminalEvent::Output(bytes) => {
                    self.receive_chunk(bytes);
                    ctx.redraw();
                }
                TerminalEvent::Exit(code) => {
                    if self.ended_with().is_some() {
                        continue;
                    }
                    // Everything it wrote before it ended is on the screen before the bar says so
                    if let Some((chunk, from)) = self.link.unread.take() {
                        self.receive_chunk(chunk[from..].to_vec());
                    }
                    self.feed_held();
                    while let Some(chunk) = bridge.pop_output() {
                        self.feed(&chunk);
                    }
                    if let Some(callback) = &mut self.link.on_exit {
                        callback(code);
                    }
                    self.mark_ended(code.unwrap_or(0));
                    ctx.emit(Action::Custom(ACTION_EXIT.to_owned()));
                    ctx.redraw();
                }
                TerminalEvent::Error(message) => {
                    self.fail(message);
                    ctx.emit(Action::Custom(ACTION_TRANSPORT_ERROR.to_owned()));
                    self.link.failed = false;
                }
            }
        }
    }

    /// Reads what waits in the bridge, for as long as a tick may take, and returns how many bytes that were. The rest is read in
    /// the next one.
    fn read_output(&mut self, bridge: &InMemoryTerminalBridge) -> usize {
        // A browser has no such clock, the bytes are the only limit there.
        #[cfg(not(target_arch = "wasm32"))]
        let begun = std::time::Instant::now();
        let mut read = 0;
        while read < OUTPUT_BUDGET {
            #[cfg(not(target_arch = "wasm32"))]
            if read >= OUTPUT_LEAST && begun.elapsed() >= self.link.output_time {
                break;
            }
            let waiting = self.link.unread.take().or_else(|| bridge.pop_output().map(|chunk| (chunk, 0)));
            let Some((chunk, from)) = waiting else {
                break;
            };
            let to = chunk.len().min(from + OUTPUT_PIECE);
            read += to - from;
            self.receive_chunk(chunk[from..to].to_vec());
            if to < chunk.len() {
                self.link.unread = Some((chunk, to));
            }
        }
        read
    }

    /// Gives a tick another time to read output in, for a test.
    #[cfg(test)]
    pub(super) fn set_output_time(&mut self, time: Duration) {
        self.link.output_time = time;
    }

    /// Ticks the program of the pane, and says so when it ended.
    fn pump_program(&mut self, ctx: &mut EventCtx, dt: f32) {
        if let Some(mut program) = self.link.program.take() {
            let mut out = ProgramOutput::new();
            if program.is_running() {
                program.update(dt, &mut out);
            }
            self.link.program = Some(program);
            if !out.is_empty() {
                ctx.redraw();
            }
            self.show_program_output(&mut out);
        }
        if let Some(code) = self.link.program_exit.take() {
            if let Some(callback) = &mut self.link.on_exit {
                callback(Some(code));
            }
            self.mark_ended(code);
            ctx.emit(Action::Custom(ACTION_EXIT.to_owned()));
            ctx.redraw();
        }
    }

    /// Separate DEC synchronized updates even when one transport read straddles several frames.
    fn receive_chunk(&mut self, mut chunk: Vec<u8>) {
        let mut start = 0;
        while start < chunk.len() {
            let holding = self.source.synchronized_output();
            let marker = if holding { SYNC_END } else { SYNC_BEGIN };
            let rest = &chunk[start..];
            let Some(len) = through_marker(&mut self.link.sync_prefix, rest, marker) else {
                if holding && self.link.held_bytes.saturating_add(rest.len()) <= 4 * OUTPUT_BUDGET {
                    self.link.held_bytes += rest.len();
                    if start > 0 {
                        chunk.drain(..start);
                    }
                    self.link.held.push(chunk);
                } else {
                    if holding {
                        self.feed_held();
                    }
                    self.feed(rest);
                }
                return;
            };
            if holding {
                self.feed_held();
            }
            self.feed(&rest[..len]);
            start += len;
        }
    }
    /// Feeds what was held back for a frame that was to be shown whole.
    fn feed_held(&mut self) {
        self.link.held_for = 0.0;
        self.link.sync_prefix = 0;
        self.link.held_bytes = 0;
        for chunk in std::mem::take(&mut self.link.held) {
            self.feed(&chunk);
        }
    }
}
