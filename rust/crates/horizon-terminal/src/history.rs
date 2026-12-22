//! The history of the lines run: the C# `TerminalHistory`'s file, its rules for what is kept, and the loading and
//! writing of it, over the one history model the crate has, [`features::TerminalHistory`], and the cursor the arrows
//! step with, [`features::HistoryCursor`].
//!
//! The lines that were run, in every shell of every tab, kept in one file (`history.txt` next to the settings), the
//! newest last, a line the same as the one before it kept once, blank lines not at all, at most a limit of them. The
//! file is read as the program starts and written after every line, so a second program sees what the first ran once
//! it starts. This module never picks the file or the folder itself: a caller names a path, or hands over text or a
//! stream, so it works the same natively, in a test, and on `wasm32` (where a path is only ever an error).
//!
//! What C# keeps that the shared model does not, and is here:
//! - a line is trimmed at both ends before it is looked at (`  dir  ` is `dir`), where [`TerminalHistory::push`] only
//!   takes the line break off; [`TerminalHistoryExt::add`] says whether the line went in;
//! - a file is read by lines split at `\n`, `\r\n` or a lone `\r`, each as an added line;
//! - [`HistoryStore`] is the file-backed history: loaded once, when first needed ([`HistoryStore::deferred`]) or at
//!   once, written after every line added and when cleared.
//!
//! The stepping is [`LineEditor::history_up`] and [`history_down`](LineEditor::history_down) over the shared
//! [`HistoryCursor`], which has the C# `Step` rules (up from what is typed keeps it, down past the newest brings it back,
//! nothing further in either direction).

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::features::{LineEditor, TerminalHistory};

/// The file the history is kept in, next to the settings.
pub const FILE: &str = "history.txt";

/// How many lines are kept unless the settings say otherwise.
pub const DEFAULT_LIMIT: usize = 1000;

/// The lines of a text as a file of them is read: split at `\n`, `\r\n` or a lone `\r` (what `ReadAllLines` does), no
/// empty line left after a final break.
pub fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
        let line = &rest[..end];
        let mut after = &rest[end..];
        if let Some(stripped) = after.strip_prefix("\r\n") {
            after = stripped;
        } else if !after.is_empty() {
            after = &after[1..];
        }
        rest = after;
        Some(line)
    })
}

/// The lines a history file's text says, as a history keeps them (trimmed, no blank, no line twice running, only the
/// newest `limit` of them), for whoever keeps its lines apart from a [`TerminalHistory`] (`LineProgram::set_history`).
#[must_use]
pub fn lines_of(text: &str, limit: usize) -> Vec<String> {
    let mut history = TerminalHistory::new(limit);
    history.load_text(text);
    history.entries().to_vec()
}

/// The text of a history file: every line, each followed by a `\n`, nothing for none.
#[must_use]
pub fn text_of<S: AsRef<str>>(lines: &[S]) -> String {
    let mut text = String::with_capacity(lines.iter().map(|line| line.as_ref().len() + 1).sum());
    for line in lines {
        text.push_str(line.as_ref());
        text.push('\n');
    }
    text
}

/// What the C# history does on top of the shared [`TerminalHistory`].
pub trait TerminalHistoryExt {
    /// Puts a line in, last, unless it is blank or the same as the last one (after trimming it). `true` if it went in.
    /// The oldest line goes when the limit is passed.
    fn add(&mut self, line: &str) -> bool;

    /// Reads the lines of a text in as lines added, each as [`add`](Self::add) takes it, and says how many went in.
    fn load_text(&mut self, text: &str) -> usize;

    /// Reads a stream of text in (UTF-8, anything that is not it is what it is lossily). The count that went in.
    fn load_reader(&mut self, reader: impl Read) -> io::Result<usize>;

    /// The text of the file this history is written as.
    fn to_text(&self) -> String;

    /// Writes the history as its file is written, to a stream.
    fn write_to(&self, writer: impl Write) -> io::Result<()>;

    /// Reads a file in, if it is there (a file that is not there adds nothing). The path is the caller's.
    fn load_path(&mut self, path: &Path) -> io::Result<usize>;

    /// Writes the file. The path is the caller's, and the folder it is in is not made.
    fn save_path(&self, path: &Path) -> io::Result<()>;
}

impl TerminalHistoryExt for TerminalHistory {
    fn add(&mut self, line: &str) -> bool {
        let line = line.trim();
        if line.is_empty() || self.entries().last().is_some_and(|last| last == line) {
            return false;
        }
        self.push(line);
        true
    }

    fn load_text(&mut self, text: &str) -> usize {
        split_lines(text).filter(|line| self.add(line)).count()
    }

    fn load_reader(&mut self, mut reader: impl Read) -> io::Result<usize> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(self.load_text(&String::from_utf8_lossy(&bytes)))
    }

    fn to_text(&self) -> String {
        text_of(self.entries())
    }

    fn write_to(&self, mut writer: impl Write) -> io::Result<()> {
        writer.write_all(self.to_text().as_bytes())
    }

    fn load_path(&mut self, path: &Path) -> io::Result<usize> {
        match std::fs::File::open(path) {
            Ok(file) => self.load_reader(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn save_path(&self, path: &Path) -> io::Result<()> {
        std::fs::write(path, self.to_text())
    }
}

/// The history of a program, kept in a file of its own if it has one: [`TerminalHistory`] with the loading and the
/// writing the C# class does. A history with no path lives as long as the run.
///
/// A history that does not read is no history and one that does not write is kept for the run at least: neither says
/// anything (the C# class swallows both), [`last_error`](Self::last_error) has the reason for whoever wants it.
#[derive(Clone, Debug)]
pub struct HistoryStore {
    history: TerminalHistory,
    path: Option<PathBuf>,
    loaded: bool,
    last_error: Option<String>,
}

impl HistoryStore {
    /// A history kept in `path` (`None` for one that lives as long as the run) with room for `limit` lines, read now.
    #[must_use]
    pub fn new(path: Option<PathBuf>, limit: usize) -> Self {
        let mut store = Self::deferred(path, limit);
        store.ensure_loaded();
        store
    }

    /// As [`new`](Self::new), but the file is read when the history is first read or added to.
    #[must_use]
    pub fn deferred(path: Option<PathBuf>, limit: usize) -> Self {
        Self {
            history: TerminalHistory::new(limit),
            path,
            loaded: false,
            last_error: None,
        }
    }

    /// The file it is kept in.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether the file has been read (a history with no path counts as read).
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Why the last read or write of the file failed, `None` when it didn't.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Reads the file once, if it was left until now.
    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(path) = &self.path {
            if let Err(error) = self.history.load_path(path) {
                self.last_error = Some(error.to_string());
            }
        }
    }

    /// How many lines are kept at most, the oldest let go of first.
    pub fn set_limit(&mut self, limit: usize) {
        self.history.set_limit(limit);
    }

    /// The lines, the newest last.
    pub fn lines(&mut self) -> &[String] {
        self.ensure_loaded();
        self.history.entries()
    }

    pub fn len(&mut self) -> usize {
        self.lines().len()
    }

    pub fn is_empty(&mut self) -> bool {
        self.lines().is_empty()
    }

    /// The history the arrows step through (with [`LineEditor::history_up`] and a [`HistoryCursor`]).
    ///
    /// [`HistoryCursor`]: crate::features::HistoryCursor
    pub fn history(&mut self) -> &TerminalHistory {
        self.ensure_loaded();
        &self.history
    }

    /// Steps `editor` back through the lines, as the up arrow does.
    pub fn step_up(
        &mut self,
        editor: &mut LineEditor,
        cursor: &mut crate::features::HistoryCursor,
    ) -> bool {
        self.ensure_loaded();
        editor.history_up(&self.history, cursor)
    }

    /// Steps `editor` forward through the lines, as the down arrow does.
    pub fn step_down(
        &mut self,
        editor: &mut LineEditor,
        cursor: &mut crate::features::HistoryCursor,
    ) -> bool {
        self.ensure_loaded();
        editor.history_down(&self.history, cursor)
    }

    /// Puts a line in (see [`TerminalHistoryExt::add`]) and writes the file when it went in.
    pub fn add(&mut self, line: &str) -> bool {
        self.add_saving(line, true)
    }

    /// [`add`](Self::add), written or not (a caller adding many lines writes once at the end with
    /// [`save`](Self::save)).
    pub fn add_saving(&mut self, line: &str, save: bool) -> bool {
        self.ensure_loaded();
        let added = self.history.add(line);
        if added && save {
            self.save();
        }
        added
    }

    /// Forgets every line, in the file too.
    pub fn clear(&mut self) {
        self.loaded = true;
        self.history.clear();
        self.save();
    }

    /// Writes the file, if there is one. What goes wrong is in [`last_error`](Self::last_error).
    pub fn save(&mut self) {
        let Some(path) = &self.path else { return };
        match self.history.save_path(path) {
            Ok(()) => self.last_error = None,
            Err(error) => self.last_error = Some(error.to_string()),
        }
    }
}
