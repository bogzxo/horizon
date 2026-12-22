use crate::Row;
use crate::program::LineInput;
use crate::program::line_core::{HistoryNav, HistoryView, LineCore, LineEnv, LineEvent};

#[derive(Clone, Debug, Default)]
pub struct TerminalHistory {
    entries: Vec<String>,
    limit: usize,
}

impl TerminalHistory {
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            limit: limit.max(1),
        }
    }
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        self.trim();
    }
    #[must_use]
    pub fn entries(&self) -> &[String] {
        &self.entries
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    pub fn push(&mut self, line: impl Into<String>) {
        let line = line.into();
        let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
        if trimmed.trim().is_empty() {
            return;
        }
        if self.entries.last().is_some_and(|last| last == &trimmed) {
            return;
        }
        self.entries.push(trimmed);
        self.trim();
    }
    fn trim(&mut self) {
        while self.entries.len() > self.limit {
            self.entries.remove(0);
        }
    }

    #[must_use]
    pub fn search_prev(&self, query: &str, from: Option<usize>) -> Option<usize> {
        if self.entries.is_empty() {
            return None;
        }
        let start = from.unwrap_or(self.entries.len()).min(self.entries.len());
        for i in (0..start).rev() {
            if query.is_empty() || self.entries[i].contains(query) {
                return Some(i);
            }
        }
        None
    }

    #[must_use]
    pub fn search_next(&self, query: &str, from: usize) -> Option<usize> {
        for i in (from + 1)..self.entries.len() {
            if query.is_empty() || self.entries[i].contains(query) {
                return Some(i);
            }
        }
        None
    }
}

/// Where the arrows are in a [`TerminalHistory`], and the line that was being typed before they were used.
#[derive(Clone, Debug, Default)]
pub struct HistoryCursor {
    nav: HistoryNav,
}

impl HistoryCursor {
    pub fn reset(&mut self) {
        self.nav.reset();
    }
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        self.nav.at()
    }
    #[must_use]
    pub fn saved_draft(&self) -> &str {
        self.nav.saved()
    }
}

/// What a [`LineEditor`] asks of its owner after it was fed bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineEditorAction {
    /// Bytes for the screen: the line drawn, the prompt, the mark of a line given up.
    Write(String),
    /// A line was given with Return. It is on the screen already and is in the history, the line is empty. The owner
    /// answers with [`LineEditor::write`], which draws the line under what it says, or with [`LineEditor::redraw`].
    Submit(String),
    /// The line was given up with control and C, its `^C` is on the screen and the prompt has been drawn again.
    Interrupt,
}

/// A line read the way a shell reads one, for an owner that has no [`LineHost`](crate::program::LineHost): the text and
/// the caret in it, edited by calls or by the bytes keys send ([`input`](Self::input)), with the prompt, the viewport
/// of a line wider than the terminal, the completion shown dim, history on the arrows, and the bytes that draw it.
///
/// It is the same editing the programs of a pane use ([`LineProgram`](crate::program::LineProgram)), so the keys do
/// the same in both. The caret is a byte index on a character boundary. A step is a character and the marks that
/// combine after it.
#[derive(Clone, Debug)]
pub struct LineEditor {
    core: LineCore,
    input: LineInput,
    prompt: String,
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

/// The prompt, the completion and the colours of an editor, which its owner hands each call of it.
struct EditorEnv<'a, C, K> {
    prompt: &'a str,
    complete: C,
    colour: K,
}

impl<C, K> LineEnv for EditorEnv<'_, C, K>
where
    C: FnMut(&str) -> Option<String>,
    K: FnMut(&str) -> Option<String>,
{
    fn prompt(&self) -> String {
        self.prompt.to_owned()
    }
    fn complete(&mut self, text: &str) -> Option<String> {
        (self.complete)(text)
    }
    fn colour(&mut self, text: &str) -> Option<String> {
        (self.colour)(text)
    }
}

impl LineEditor {
    /// An editor with the prompt `> ` over 80 columns.
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: LineCore::new(80),
            input: LineInput::new(),
            prompt: "> ".to_owned(),
        }
    }
    #[must_use]
    pub fn text(&self) -> &str {
        self.core.text()
    }
    /// The caret as a byte index into [`text`](Self::text).
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.core.caret()
    }
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.core.set_text(&text.into());
    }
    pub fn clear(&mut self) {
        self.core.clear();
    }
    pub fn insert_str(&mut self, s: &str) {
        self.core.insert_str(s);
    }
    pub fn insert_char(&mut self, ch: char) {
        let mut tmp = [0u8; 4];
        self.insert_str(ch.encode_utf8(&mut tmp));
    }
    pub fn backspace(&mut self) -> bool {
        self.core.backspace()
    }
    pub fn delete(&mut self) -> bool {
        self.core.delete()
    }
    pub fn move_left(&mut self) -> bool {
        self.core.move_left()
    }
    pub fn move_right(&mut self) -> bool {
        self.core.move_right()
    }
    pub fn move_home(&mut self) {
        self.core.move_home();
    }
    pub fn move_end(&mut self) {
        self.core.move_end();
    }
    /// Back over the spaces and a word, or one mark of punctuation.
    pub fn move_word_left(&mut self) {
        self.core.move_word_left();
    }
    /// Forward over the spaces and a word, or one mark of punctuation.
    pub fn move_word_right(&mut self) {
        self.core.move_word_right();
    }
    pub fn kill_to_end(&mut self) -> String {
        self.core.kill_to_end()
    }
    pub fn kill_to_start(&mut self) -> String {
        self.core.kill_to_start()
    }

    pub fn history_up(&mut self, history: &TerminalHistory, cursor: &mut HistoryCursor) -> bool {
        self.step(history, cursor, false)
    }
    pub fn history_down(&mut self, history: &TerminalHistory, cursor: &mut HistoryCursor) -> bool {
        self.step(history, cursor, true)
    }

    fn step(&mut self, history: &TerminalHistory, cursor: &mut HistoryCursor, down: bool) -> bool {
        match cursor.nav.step(history.entries(), self.core.text(), down) {
            Some(line) => {
                self.core.set_text(&line);
                true
            }
            None => false,
        }
    }

    /// What is written before the line, with any colours it wants. Escape sequences in it take no room.
    pub fn set_prompt(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
    }
    #[must_use]
    pub fn prompt(&self) -> &str {
        &self.prompt
    }
    /// How wide the terminal is, in cells, at least two.
    pub fn set_columns(&mut self, columns: usize) {
        self.core.set_columns(columns);
    }
    #[must_use]
    pub fn columns(&self) -> usize {
        self.core.columns()
    }
    /// The completion shown dim after the caret as of the last drawing, which Tab or Right at the end takes.
    #[must_use]
    pub fn suggestion(&self) -> Option<&str> {
        self.core.suggestion()
    }
    /// How many cells a text takes, its escape sequences taking none.
    #[must_use]
    pub fn visible_length(text: &str) -> usize {
        crate::program::visible_length(text)
    }

    /// The prompt and the line drawn again where the cursor's row is, the caret put where it is in the line.
    /// `complete` gives what would complete the text, `colour` the text coloured, both `None` for nothing.
    pub fn redraw(
        &mut self,
        complete: impl FnMut(&str) -> Option<String>,
        colour: impl FnMut(&str) -> Option<String>,
    ) -> String {
        let mut env = EditorEnv {
            prompt: &self.prompt,
            complete,
            colour,
        };
        self.core.redraw(&mut env)
    }

    /// Text written above the line, newlines and all, the line drawn again under it.
    pub fn write(
        &mut self,
        text: &str,
        complete: impl FnMut(&str) -> Option<String>,
        colour: impl FnMut(&str) -> Option<String>,
    ) -> String {
        let mut env = EditorEnv {
            prompt: &self.prompt,
            complete,
            colour,
        };
        self.core.write_above(text, &mut env)
    }

    /// Feeds what a read of the terminal's input returned. It may end in the middle of a character or of an escape
    /// sequence, which the next read finishes. The keys edit the line, a line given goes into `history`, and what is to
    /// be done about it comes back in order.
    pub fn input(
        &mut self,
        bytes: &[u8],
        history: &mut TerminalHistory,
        cursor: &mut HistoryCursor,
        complete: impl FnMut(&str) -> Option<String>,
        colour: impl FnMut(&str) -> Option<String>,
    ) -> Vec<LineEditorAction> {
        let mut env = EditorEnv {
            prompt: &self.prompt,
            complete,
            colour,
        };
        let mut actions = Vec::new();
        for key in self.input.read(bytes) {
            let mut events = Vec::new();
            {
                let mut view = HistoryView {
                    entries: history.entries(),
                    nav: &mut cursor.nav,
                };
                self.core.key(key, &mut env, &mut view, &mut events);
            }
            for event in events {
                match event {
                    LineEvent::Draw(text) => actions.push(LineEditorAction::Write(text)),
                    LineEvent::Submit(given) => {
                        history.push(given.as_str());
                        actions.push(LineEditorAction::Submit(given));
                        actions.push(LineEditorAction::Write(self.core.redraw(&mut env)));
                    }
                    LineEvent::Interrupted => {
                        actions.push(LineEditorAction::Interrupt);
                        actions.push(LineEditorAction::Write(self.core.redraw(&mut env)));
                    }
                }
            }
        }
        actions
    }

    /// Lets go of a character or a sequence that was cut by the end of a read, as when the terminal is reset.
    pub fn reset_input(&mut self) {
        self.input.reset();
    }

    /// Time passing, `dt` seconds. An escape that nothing came after was the Escape key, and is let go of.
    pub fn tick(&mut self, dt: f32) {
        self.input.tick(dt);
    }
}

#[derive(Clone, Debug, Default)]
pub struct IncrementalSearch {
    pub query: String,
    pub match_index: Option<usize>,
    original: String,
}

impl IncrementalSearch {
    pub fn begin(&mut self, current_line: &str) {
        self.query.clear();
        self.match_index = None;
        self.original = current_line.to_string();
    }
    #[must_use]
    pub fn original(&self) -> &str {
        &self.original
    }
    pub fn cancel(&mut self) -> String {
        let o = std::mem::take(&mut self.original);
        self.query.clear();
        self.match_index = None;
        o
    }
    pub fn push_char(&mut self, ch: char, history: &TerminalHistory, editor: &mut LineEditor) {
        self.query.push(ch);
        self.apply(history, editor, true);
    }
    pub fn backspace(&mut self, history: &TerminalHistory, editor: &mut LineEditor) {
        self.query.pop();
        self.apply(history, editor, true);
    }
    pub fn next(&mut self, history: &TerminalHistory, editor: &mut LineEditor) {
        self.apply(history, editor, false);
    }
    fn apply(&mut self, history: &TerminalHistory, editor: &mut LineEditor, first: bool) {
        let from = if first {
            history.entries().len()
        } else {
            self.match_index.unwrap_or(history.entries().len())
        };
        if let Some(i) = history.search_prev(&self.query, Some(from)) {
            self.match_index = Some(i);
            editor.set_text(history.entries()[i].clone());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLink {
    pub target: String,
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalProblem {
    pub file: String,
    pub line: usize,
    pub column: Option<usize>,
    pub message: String,
    pub row: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionRange {
    pub start_row: usize,
    pub start_col: usize,
    pub end_row: usize,
    pub end_col: usize,
}

impl SelectionRange {
    #[must_use]
    pub fn normalized(self) -> Self {
        if (self.end_row, self.end_col) < (self.start_row, self.start_col) {
            Self {
                start_row: self.end_row,
                start_col: self.end_col,
                end_row: self.start_row,
                end_col: self.start_col,
            }
        } else {
            self
        }
    }
}

#[must_use]
pub fn find_links_in_row(row: &Row, row_index: usize) -> Vec<TerminalLink> {
    let text = row.text();
    let mut out = Vec::new();
    for token in ["https://", "http://", "file://"] {
        let mut start = 0usize;
        while let Some(pos) = text[start..].find(token) {
            let s = start + pos;
            let mut e = s;
            for (i, ch) in text[s..].char_indices() {
                if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']') {
                    break;
                }
                e = s + i + ch.len_utf8();
            }
            out.push(TerminalLink {
                target: text[s..e].to_string(),
                row: row_index,
                start_col: s,
                end_col: e,
            });
            start = e.max(s + token.len());
        }
    }
    out
}

#[must_use]
pub fn find_problem_in_row(row: &Row, row_index: usize) -> Option<TerminalProblem> {
    let text = row.text();
    // simple file:line(:col)? pattern
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b':' {
            // parse preceding path-ish token
            let mut s = i;
            while s > 0 && !bytes[s - 1].is_ascii_whitespace() {
                s -= 1;
            }
            let mut j = i + 1;
            let mut line_num: usize = 0;
            let mut has_digit = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                has_digit = true;
                line_num = line_num.saturating_mul(10) + (bytes[j] - b'0') as usize;
                j += 1;
            }
            if has_digit && j > i + 1 {
                let mut col = None;
                let mut k = j;
                if k < bytes.len() && bytes[k] == b':' {
                    k += 1;
                    let mut cnum: usize = 0;
                    let mut has = false;
                    while k < bytes.len() && bytes[k].is_ascii_digit() {
                        has = true;
                        cnum = cnum.saturating_mul(10) + (bytes[k] - b'0') as usize;
                        k += 1;
                    }
                    if has {
                        col = Some(cnum);
                        j = k;
                    }
                }
                let file = text[s..i].to_string();
                if looks_like_path(&file) {
                    let msg = text[j..].trim_start_matches(':').trim().to_string();
                    return Some(TerminalProblem {
                        file,
                        line: line_num,
                        column: col,
                        message: msg,
                        row: row_index,
                    });
                }
            }
        }
        i += 1;
    }
    None
}

fn looks_like_path(s: &str) -> bool {
    if s.len() < 3 {
        return false;
    }
    s.contains('/') || s.contains('\\') || s.contains('.')
}

#[must_use]
pub fn search_rows<'a>(
    rows: impl IntoIterator<Item = &'a Row>,
    needle: &str,
) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (row_idx, row) in rows.into_iter().enumerate() {
        let text = row.text();
        let mut start = 0usize;
        while let Some(pos) = text[start..].find(needle) {
            let col = start + pos;
            out.push((row_idx, col));
            start = col + needle.len().max(1);
        }
    }
    out
}

/// Shell completion model (portable). Hosts can provide command/path candidates.
pub trait CompletionProvider {
    fn complete(&self, line: &str, cursor: usize) -> Vec<CompletionItem>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert: String,
    pub kind: CompletionKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Command,
    File,
    Folder,
    Keyword,
    Other,
}

#[derive(Clone, Debug, Default)]
pub struct BasicCompletionProvider {
    pub commands: Vec<String>,
}

impl CompletionProvider for BasicCompletionProvider {
    fn complete(&self, line: &str, cursor: usize) -> Vec<CompletionItem> {
        let cursor = cursor.min(line.len());
        let prefix_start = line[..cursor]
            .rfind(|c: char| c.is_whitespace())
            .map(|i| i + 1)
            .unwrap_or(0);
        let prefix = &line[prefix_start..cursor];
        if prefix.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for cmd in &self.commands {
            if cmd.starts_with(prefix) {
                out.push(CompletionItem {
                    label: cmd.clone(),
                    insert: cmd.clone(),
                    kind: CompletionKind::Command,
                });
            }
        }
        out
    }
}

/// Convenience wrapper to extract plain text for selection over terminal rows.
#[must_use]
pub fn selection_text(rows: &[Row], sel: SelectionRange) -> String {
    let sel = sel.normalized();
    let mut out = String::new();
    for (i, row) in rows
        .iter()
        .enumerate()
        .take(sel.end_row + 1)
        .skip(sel.start_row)
    {
        if i > sel.start_row {
            out.push('\n');
        }
        let from = if i == sel.start_row { sel.start_col } else { 0 };
        let to = if i == sel.end_row {
            sel.end_col.min(row.cells.len())
        } else {
            row.cells.len()
        };
        let mut line = String::new();
        for cell in row.cells.iter().take(to).skip(from.min(to)) {
            if cell.is_continuation() {
                continue;
            }
            line.push(cell.ch);
            line.push_str(&cell.combining);
        }
        if i != sel.end_row {
            out.push_str(line.trim_end());
        } else {
            out.push_str(&line);
        }
    }
    out
}
