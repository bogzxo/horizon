//! Programs that run in a tab of their own until they end, and the problems that are read from what they write.

use std::path::Path;

#[cfg(not(target_arch = "wasm32"))]
use horizon_terminal::host::TerminalProcessConfig;
use horizon_terminal::line_syntax::{ShellKind, shell_kind_of};
use horizon_terminal::problems::Problem;
use horizon_terminal::profiles::TerminalProfile;

use super::TerminalTabs;
use super::events::TerminalEvent;
use super::tab::{TerminalTab, TerminalTabId};
use crate::terminal_widget::TerminalWidget;

/// For how long a text waits for a shell that starts and never says that it is at its prompt, in seconds.
pub(super) const SHELL_STARTS_WITHIN: f32 = 8.0;

/// The program and the arguments that run a command line in the shell of a profile, so that nothing but that shell reads it.
///
/// PowerShell gets it encoded and ends with the code of the last program in it.
#[must_use]
pub fn build_task_command(profile: &TerminalProfile, command: &str) -> (String, Vec<String>) {
    let base = profile.process_config(None).ok();
    let program = base
        .as_ref()
        .map(|cfg| cfg.command.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| profile.command.clone());

    match shell_kind_of(profile) {
        _ if profile.is_wsl() => {
            let mut args = base.map(|cfg| cfg.args).unwrap_or_default();
            args.extend(["--exec".to_owned(), "bash".to_owned(), "-c".to_owned(), command.to_owned()]);
            (program, args)
        }
        ShellKind::PowerShell => {
            let script = format!(
                "$global:LASTEXITCODE = 0\n{command}\nif ($?) {{ exit 0 }}\nif ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}\nexit 1"
            );
            let encoded = encode_utf16_le_base64(&script);
            (
                program,
                vec![
                    "-NoLogo".to_owned(),
                    "-NonInteractive".to_owned(),
                    "-EncodedCommand".to_owned(),
                    encoded,
                ],
            )
        }
        ShellKind::Cmd => (program, vec!["/s".to_owned(), "/c".to_owned(), command.to_owned()]),
        _ => (program, vec!["-c".to_owned(), command.to_owned()]),
    }
}

/// What PowerShell wants after `-EncodedCommand`: the text in UTF-16, as base64.
fn encode_utf16_le_base64(input: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(input.len() * 2);
    for unit in input.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// A problem that was read from what a program wrote, with its line and column counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalProblem {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub warning: bool,
    pub matcher: String,
}

impl TerminalProblem {
    /// What a [`Problem`] is with its path from `base_folder` on and the compiler's code behind the message, `text (CS1061)`.
    #[must_use]
    pub fn from_horizon(problem: Problem, base_folder: Option<&str>) -> Self {
        let resolved = resolve_problem_path(&problem.file, base_folder);
        Self {
            path: resolved,
            line: problem.line.saturating_sub(1),
            column: problem.column.saturating_sub(1),
            message: code_after(&problem.message),
            warning: problem.warning,
            matcher: problem.matcher,
        }
    }

    /// Whether it is the same problem at the same place.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.line == other.line
            && self.column == other.column
            && self.warning == other.warning
            && self.message == other.message
            && same_path(&self.path, &other.path)
    }
}

/// `CS1061: text` as `text (CS1061)`.
#[must_use]
pub fn code_after(message: &str) -> String {
    let Some((code, rest)) = message.split_once(": ") else {
        return message.to_owned();
    };
    if is_compiler_code(code) && !rest.is_empty() {
        format!("{rest} ({code})")
    } else {
        message.to_owned()
    }
}

/// The code in `text (CS0029)`, empty without one.
#[must_use]
pub fn code_of(message: &str) -> &str {
    let trimmed = message.trim_end();
    let Some(without_close) = trimmed.strip_suffix(')') else {
        return "";
    };
    let Some(open) = without_close.rfind('(') else {
        return "";
    };
    let candidate = &without_close[open + 1..];
    if is_compiler_code(candidate) { candidate } else { "" }
}

fn is_compiler_code(code: &str) -> bool {
    let letters_end = code.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(code.len());
    letters_end > 0 && letters_end < code.len() && code[letters_end..].bytes().all(|b| b.is_ascii_digit())
}

fn resolve_problem_path(raw: &str, base_folder: Option<&str>) -> String {
    let path = Path::new(raw);
    if path.is_absolute() {
        return raw.to_owned();
    }
    if let Some(base) = base_folder.filter(|s| !s.is_empty()) {
        return Path::new(base).join(path).to_string_lossy().into_owned();
    }
    raw.to_owned()
}

/// Whether two paths are the same file by their letters: slashes of both kinds are equal, and large and small letters on
/// Windows and macOS.
#[must_use]
pub fn same_path(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let insensitive = cfg!(any(windows, target_os = "macos"));
    a.chars().zip(b.chars()).all(|(ca, cb)| {
        let ca = if ca == '\\' { '/' } else { ca };
        let cb = if cb == '\\' { '/' } else { cb };
        if insensitive { ca.eq_ignore_ascii_case(&cb) } else { ca == cb }
    })
}

/// A task that runs in a tab.
#[derive(Clone, Debug)]
pub(super) struct TaskWatch {
    pub(super) tab: TerminalTabId,
    pub(super) key: Option<String>,
    /// When it began by the clock of the program, see [`TerminalTabs::set_time`].
    pub(super) began: Option<f64>,
}

/// A text that goes to a shell as soon as it has started.
#[derive(Clone, Debug)]
pub(super) struct WaitingText {
    pub(super) tab: TerminalTabId,
    text: String,
    waited: f32,
}

impl TerminalTabs {
    /// Runs the command of a task as a process of its own in a tab, through the shell of a profile and quoted as that wants it,
    /// see [`build_task_command`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_task_in_tab(
        &mut self,
        tab_id: TerminalTabId,
        key: Option<String>,
        profile: &TerminalProfile,
        folder: &str,
        command: &str,
    ) -> std::io::Result<()> {
        let (program, args) = build_task_command(profile, command);
        let config = TerminalProcessConfig {
            command: program,
            args,
            cwd: (!folder.is_empty()).then(|| std::path::PathBuf::from(folder)),
            ..Default::default()
        };
        self.run_process_in_tab(tab_id, key, config, Some(profile))
    }

    /// Runs a program in a tab with exactly these arguments, this environment and this folder, and waits for its exit code. No
    /// shell reads the arguments unless `config` starts one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_process_in_tab(
        &mut self,
        tab_id: TerminalTabId,
        key: Option<String>,
        mut config: TerminalProcessConfig,
        profile: Option<&TerminalProfile>,
    ) -> std::io::Result<()> {
        let find = self.find_program.clone();
        let folder = config
            .cwd
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty());
        let pane = self
            .tab_mut(tab_id)
            .and_then(TerminalTab::active_pane_mut)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "terminal tab not found"))?;
        let command = config.command.clone();
        pane.spawn_process_by(&command, folder.as_deref(), move |_| {
            // Looking through many folders can take a while, so it isn't done on the thread of the window.
            if let Some(at) = find.and_then(|find| find(&config.command)) {
                config.command = at.to_string_lossy().into_owned();
            }
            Ok(config)
        });
        pane.set_profile(profile, folder.as_deref());
        if let Some(tab) = self.tab_mut(tab_id) {
            tab.keep_on_exit = true;
            tab.last_exit_code = None;
            tab.was_canceled = false;
        }
        self.task_watches.retain(|w| w.tab != tab_id);
        let began = self.time.as_ref().map(|time| (time.seconds)());
        self.task_watches.push(TaskWatch { tab: tab_id, key, began });
        Ok(())
    }

    /// The tab of a task, see [`task_tab`](Self::task_tab).
    #[must_use]
    pub fn tab_for_key(&self, key: &str) -> Option<TerminalTabId> {
        self.tabs.iter().find(|t| t.tag.as_deref() == Some(key)).map(|t| t.id)
    }

    /// Whether a task still runs.
    #[must_use]
    pub fn task_running(&self, key: &str) -> bool {
        self.task_watches.iter().any(|w| w.key.as_deref() == Some(key))
    }

    /// Ends a task that runs, and says so with [`TerminalEvent::TaskFinished`] and the code `-1`. Its tab stays, so that what it
    /// wrote can be read. `false` when it doesn't run.
    pub fn cancel_task(&mut self, key: &str) -> bool {
        let Some(tab_id) = self.tab_for_key(key) else {
            return false;
        };
        let watched = self
            .task_watches
            .iter()
            .any(|w| w.tab == tab_id && w.key.as_deref() == Some(key));
        if !watched {
            return false;
        }
        self.task_watches.retain(|w| w.tab != tab_id);
        let output = self
            .tab(tab_id)
            .and_then(TerminalTab::active_pane)
            .and_then(TerminalWidget::emulator)
            .map(|emu| emu.terminal().all_text())
            .unwrap_or_default();
        if let Some(tab) = self.tab_mut(tab_id) {
            tab.close_all_transports();
            tab.keep_on_exit = true;
            tab.last_exit_code = Some(-1);
            tab.was_canceled = true;
            if let Some(pane) = tab.active_pane_mut() {
                pane.feed_str("\r\n\x1b[2mTask canceled\x1b[0m\r\n");
                pane.set_show_ended(false);
            }
        }
        self.events.borrow_mut().push(TerminalEvent::TaskFinished {
            tab: tab_id,
            key: Some(key.to_owned()),
            code: -1,
            output,
        });
        true
    }

    /// The tab of a task, the one it had before or a new one. Nothing is started in it yet.
    pub fn task_tab(&mut self, key: &str, title: impl Into<String>, folder: &str, profile_name: Option<&str>) -> TerminalTabId {
        if let Some(id) = self.tab_for_key(key) {
            return id;
        }
        let profile = profile_name
            .filter(|s| !s.is_empty())
            .and_then(|s| self.profiles.profile_called(s))
            .or_else(|| self.profiles.usual())
            .cloned()
            .unwrap_or_else(|| TerminalProfile::new("shell", ""));
        let id = self.open_tab(Some(&profile), Some(folder), false);
        if let Some(tab) = self.tab_mut(id) {
            tab.tag = Some(key.to_owned());
            tab.renamed = Some(title.into());
            tab.keep_on_exit = true;
        }
        id
    }

    pub(super) fn process_pending_exits(&mut self) {
        let exits = std::mem::take(&mut *self.pending_exits.borrow_mut());
        for (tab_id, code) in exits {
            let exit_code = code.unwrap_or(-1);
            let mut keep = false;
            if let Some(pos) = self.task_watches.iter().position(|w| w.tab == tab_id) {
                let watch = self.task_watches.remove(pos);
                let output = self
                    .tab(tab_id)
                    .and_then(TerminalTab::active_pane)
                    .and_then(TerminalWidget::emulator)
                    .map(|emu| emu.terminal().all_text())
                    .unwrap_or_default();
                if let Some(tab) = self.tab_mut(tab_id) {
                    tab.keep_on_exit = true;
                    tab.last_exit_code = Some(exit_code);
                    if let Some(pane) = tab.active_pane_mut() {
                        pane.feed_str(&format!("\r\n\x1b[2mTask ended with {exit_code}\x1b[0m\r\n"));
                        pane.set_show_ended(false);
                    }
                }
                self.events.borrow_mut().push(TerminalEvent::TaskFinished {
                    tab: tab_id,
                    key: watch.key,
                    code: exit_code,
                    output,
                });
                keep = true;
            } else if let Some(tab) = self.tab_mut(tab_id) {
                tab.last_exit_code = Some(exit_code);
                keep = tab.keep_on_exit;
            }
            if !keep && self.options.close_on_exit && exit_code == 0 {
                self.close_tab(tab_id);
            }
        }
    }

    /// Runs `text` in the pane in front, as if somebody had pasted it and pressed Enter. A shell that only just started
    /// gets it with its first prompt. `Err` says why nothing is run.
    pub fn run_text(&mut self, text: &str) -> Result<(), &'static str> {
        let text = text.trim_end_matches(['\r', '\n']);
        let (Some(tab), Some(pane)) = (self.active_tab, self.active_pane_mut()) else {
            return Err("No terminal is open");
        };
        if line_at(pane) == PromptLine::Begun {
            return Err("Something is already written in the terminal. Run it or delete it first");
        }
        if is_silent(pane) {
            self.waiting_texts.push(WaitingText {
                tab,
                text: text.to_owned(),
                waited: 0.0,
            });
        } else {
            paste_and_run(pane, text);
        }
        Ok(())
    }

    /// Hands on what waited for a shell to start. Whether something still waits.
    pub(super) fn give_waiting_texts(&mut self, dt: f32) -> bool {
        for mut waiting in std::mem::take(&mut self.waiting_texts) {
            waiting.waited += dt;
            let Some(pane) = self.tab_mut(waiting.tab).and_then(TerminalTab::active_pane_mut) else {
                continue;
            };
            // Not every shell says when it is at its prompt. One that has printed something reads what is typed.
            let is_ready = match line_at(pane) {
                PromptLine::Empty => true,
                // Somebody was faster, and nothing is added to what they write.
                PromptLine::Begun => continue,
                PromptLine::Unknown => waiting.waited >= 1.0 && !is_silent(pane),
            };
            if is_ready || waiting.waited >= SHELL_STARTS_WITHIN {
                paste_and_run(pane, &waiting.text);
            } else {
                self.waiting_texts.push(waiting);
            }
        }
        !self.waiting_texts.is_empty()
    }
}

/// What is written at the prompt of a shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PromptLine {
    Empty,
    Begun,
    /// The shell isn't at its prompt, or never says so.
    Unknown,
}

pub(super) fn line_at(pane: &TerminalWidget) -> PromptLine {
    let Some(emulator) = pane.emulator() else {
        return PromptLine::Unknown;
    };
    let (terminal, tracker) = (emulator.terminal(), emulator.tracker());
    match tracker.input(terminal).filter(|_| tracker.at_prompt()) {
        Some(start) if start == (terminal.scrollback_len() + terminal.cursor_y(), terminal.cursor_x()) => PromptLine::Empty,
        Some(_) => PromptLine::Begun,
        None => PromptLine::Unknown,
    }
}

/// Whether the shell has not printed anything yet.
fn is_silent(pane: &TerminalWidget) -> bool {
    pane.emulator().is_some_and(|emulator| {
        let terminal = emulator.terminal();
        !emulator.tracker().marks_seen() && (terminal.scrollback_len(), terminal.cursor_y(), terminal.cursor_x()) == (0, 0, 0)
    })
}

fn paste_and_run(pane: &mut TerminalWidget, text: &str) {
    pane.paste(text);
    pane.type_text("\r");
}
