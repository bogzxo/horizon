//! The line a shell reads, as one piece of editing that the program's [`LineProgram`](super::LineProgram) and the
//! standalone [`LineEditor`](crate::features::LineEditor) share: the text, the caret in it, the history stepped by the
//! arrows, the completion shown dim after the caret, and the bytes that draw it again.
//!
//! It takes keys ([`LineKey`], read from bytes by [`LineInput`](super::line_input::LineInput)) and answers with
//! [`LineEvent`]s, the bytes for the screen and the line that was given. It reads and writes no screen itself, asks its
//! owner for the prompt, the completion and the colours through a [`LineEnv`], and keeps no history, the owner lends
//! the lines it has.
//!
//! The text is a `String` and the caret a byte index on a character boundary. The caret moves and deletes by what is
//! shown in one cell: a character with the marks that combine after it (width 0) is one step, and a wide character
//! (width 2) is one step that takes two cells, which is what the geometry of the line counts in.

use super::line_input::LineKey;
use crate::char_width;

/// What the owner of a line says about it, asked at every redraw.
pub(crate) trait LineEnv {
    /// What is written before the line, with any colours.
    fn prompt(&self) -> String;
    /// What would complete the text, the part to add after the caret.
    fn complete(&mut self, text: &str) -> Option<String>;
    /// The text coloured, `None` for plain.
    fn colour(&mut self, text: &str) -> Option<String>;
}

/// What a key did that the owner has to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LineEvent {
    /// Bytes for the screen.
    Draw(String),
    /// A line was given. It is on the screen, the line is empty, and the owner draws the prompt when it has answered.
    Submit(String),
    /// The line was given up with control and C, which is on the screen with its mark. The owner draws the prompt again.
    Interrupted,
}

/// Where the arrows are in the history, and the line that was being typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistoryNav {
    /// The line on the prompt, `None` while the line is the one being typed.
    at: Option<usize>,
    saved: String,
}

impl HistoryNav {
    pub(crate) fn at(&self) -> Option<usize> {
        self.at
    }

    pub(crate) fn saved(&self) -> &str {
        &self.saved
    }

    pub(crate) fn reset(&mut self) {
        self.at = None;
        self.saved.clear();
    }

    /// The line an arrow brings up, up for the one before and down for the one after, the line that was being typed
    /// coming back past the newest. `None` when there is nowhere to go.
    pub(crate) fn step(&mut self, entries: &[String], current: &str, down: bool) -> Option<String> {
        let count = entries.len();
        if count == 0 {
            return None;
        }
        let from = self.at.map_or(count, |at| at.min(count));
        let next = if down { from + 1 } else { from.checked_sub(1)? };
        if next > count {
            return None;
        }
        if self.at.is_none() {
            self.saved = current.to_owned();
        }
        if next == count {
            self.at = None;
            return Some(std::mem::take(&mut self.saved));
        }
        self.at = Some(next);
        Some(entries[next].clone())
    }
}

/// The history an owner lends a key: its lines, and where the arrows are in them.
pub(crate) struct HistoryView<'a> {
    pub(crate) entries: &'a [String],
    pub(crate) nav: &'a mut HistoryNav,
}

/// The editing of one line.
#[derive(Clone, Debug)]
pub(crate) struct LineCore {
    text: String,
    caret: usize,
    columns: usize,
    suggestion: Option<String>,
}

impl LineCore {
    pub(crate) fn new(columns: usize) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            columns: columns.max(2),
            suggestion: None,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The caret as a byte index into [`text`](Self::text).
    pub(crate) fn caret(&self) -> usize {
        self.caret
    }

    /// The caret as a count of characters.
    pub(crate) fn caret_chars(&self) -> usize {
        self.text[..self.caret].chars().count()
    }

    pub(crate) fn columns(&self) -> usize {
        self.columns
    }

    pub(crate) fn set_columns(&mut self, columns: usize) {
        self.columns = columns.max(2);
    }

    /// The completion shown after the caret as of the last drawing.
    pub(crate) fn suggestion(&self) -> Option<&str> {
        self.suggestion.as_deref().filter(|s| !s.is_empty())
    }

    /// Puts a text in the line, the caret at its end.
    pub(crate) fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.caret = self.text.len();
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.suggestion = None;
    }

    pub(crate) fn insert_str(&mut self, text: &str) {
        self.text.insert_str(self.caret, text);
        self.caret += text.len();
    }

    /// Removes the step before the caret. False when there is none.
    pub(crate) fn backspace(&mut self) -> bool {
        if self.caret == 0 {
            return false;
        }
        let from = previous_step(&self.text, self.caret);
        self.text.drain(from..self.caret);
        self.caret = from;
        true
    }

    /// Removes the step under the caret. False when there is none.
    pub(crate) fn delete(&mut self) -> bool {
        if self.caret >= self.text.len() {
            return false;
        }
        let to = next_step(&self.text, self.caret);
        self.text.drain(self.caret..to);
        true
    }

    pub(crate) fn move_left(&mut self) -> bool {
        if self.caret == 0 {
            return false;
        }
        self.caret = previous_step(&self.text, self.caret);
        true
    }

    pub(crate) fn move_right(&mut self) -> bool {
        if self.caret >= self.text.len() {
            return false;
        }
        self.caret = next_step(&self.text, self.caret);
        true
    }

    pub(crate) fn move_home(&mut self) {
        self.caret = 0;
    }

    pub(crate) fn move_end(&mut self) {
        self.caret = self.text.len();
    }

    pub(crate) fn move_word_left(&mut self) {
        self.caret = self.word_left();
    }

    pub(crate) fn move_word_right(&mut self) {
        self.caret = self.word_right();
    }

    /// Takes what is after the caret off and hands it back.
    pub(crate) fn kill_to_end(&mut self) -> String {
        self.text.split_off(self.caret)
    }

    /// Takes what is before the caret off and hands it back.
    pub(crate) fn kill_to_start(&mut self) -> String {
        let killed: String = self.text.drain(..self.caret).collect();
        self.caret = 0;
        killed
    }

    /// Takes the word before the caret off and hands it back.
    pub(crate) fn kill_word(&mut self) -> String {
        let from = self.word_left();
        let killed: String = self.text.drain(from..self.caret).collect();
        self.caret = from;
        killed
    }

    /// Where the caret goes with control and the left arrow: back over the spaces, then over a word, or over the one
    /// punctuation mark it is right behind, so that it never stands still.
    fn word_left(&self) -> usize {
        let mut at = self.caret;
        while let Some(c) = self.text[..at].chars().next_back() {
            if !c.is_whitespace() {
                break;
            }
            at -= c.len_utf8();
        }
        match self.text[..at].chars().next_back() {
            Some(c) if is_break(c) => at - c.len_utf8(),
            _ => {
                while let Some(c) = self.text[..at].chars().next_back() {
                    if is_break(c) {
                        break;
                    }
                    at -= c.len_utf8();
                }
                at
            }
        }
    }

    /// Where the caret goes with control and the right arrow, the way back is turned about.
    fn word_right(&self) -> usize {
        let mut at = self.caret;
        while let Some(c) = self.text[at..].chars().next() {
            if !c.is_whitespace() {
                break;
            }
            at += c.len_utf8();
        }
        match self.text[at..].chars().next() {
            Some(c) if is_break(c) => at + c.len_utf8(),
            _ => {
                while let Some(c) = self.text[at..].chars().next() {
                    if is_break(c) {
                        break;
                    }
                    at += c.len_utf8();
                }
                at
            }
        }
    }

    /// One key, and what it comes to for the owner.
    pub(crate) fn key(
        &mut self,
        key: LineKey,
        env: &mut impl LineEnv,
        history: &mut HistoryView<'_>,
        events: &mut Vec<LineEvent>,
    ) {
        match key {
            LineKey::Char(c) => {
                self.text.insert(self.caret, c);
                self.caret += c.len_utf8();
                self.changed(env, history, events);
            }
            LineKey::Enter => self.submit(env, history, events),
            LineKey::Backspace => {
                if self.backspace() {
                    self.changed(env, history, events);
                }
            }
            LineKey::Delete => {
                self.delete();
                self.changed(env, history, events);
            }
            LineKey::Tab => self.take_completion(env, history, events),
            LineKey::Left => {
                self.move_left();
                self.moved(env, events);
            }
            LineKey::Right => {
                if self.caret == self.text.len() {
                    self.take_completion(env, history, events);
                } else {
                    self.move_right();
                    self.moved(env, events);
                }
            }
            LineKey::Home => {
                self.move_home();
                self.moved(env, events);
            }
            LineKey::End => {
                self.move_end();
                self.moved(env, events);
            }
            LineKey::WordLeft => {
                self.move_word_left();
                self.moved(env, events);
            }
            LineKey::WordRight => {
                self.move_word_right();
                self.moved(env, events);
            }
            LineKey::ClearBefore => {
                self.kill_to_start();
                self.changed(env, history, events);
            }
            LineKey::DeleteWord => {
                self.kill_word();
                self.changed(env, history, events);
            }
            LineKey::Up | LineKey::Down => {
                let down = key == LineKey::Down;
                if let Some(taken) = history.nav.step(history.entries, &self.text, down) {
                    self.set_text(&taken);
                    self.moved(env, events);
                }
            }
            LineKey::ClearScreen => {
                events.push(LineEvent::Draw("\u{1b}[H\u{1b}[2J".to_owned()));
                self.moved(env, events);
            }
            LineKey::Interrupt => {
                // The line stays on the screen as it was, with the mark, and is given up
                let mut shown = String::from("\r\u{1b}[K");
                shown.push_str(&env.prompt());
                shown.push_str(&self.text);
                shown.push_str("^C\r\n");
                self.clear();
                history.nav.reset();
                events.push(LineEvent::Draw(shown));
                events.push(LineEvent::Interrupted);
            }
        }
    }

    fn moved(&mut self, env: &mut impl LineEnv, events: &mut Vec<LineEvent>) {
        events.push(LineEvent::Draw(self.redraw(env)));
    }

    fn changed(
        &mut self,
        env: &mut impl LineEnv,
        history: &mut HistoryView<'_>,
        events: &mut Vec<LineEvent>,
    ) {
        history.nav.reset();
        self.moved(env, events);
    }

    /// Tab, or Right at the end: the completion becomes part of the line.
    fn take_completion(
        &mut self,
        env: &mut impl LineEnv,
        history: &mut HistoryView<'_>,
        events: &mut Vec<LineEvent>,
    ) {
        let Some(taking) = self.suggestion().map(str::to_owned) else {
            return;
        };
        if self.caret != self.text.len() {
            return;
        }
        self.text.push_str(&taking);
        self.caret = self.text.len();
        self.changed(env, history, events);
    }

    fn submit(
        &mut self,
        env: &mut impl LineEnv,
        history: &mut HistoryView<'_>,
        events: &mut Vec<LineEvent>,
    ) {
        let given = std::mem::take(&mut self.text);
        self.caret = 0;
        self.suggestion = None;
        history.nav.reset();

        // The line as it was given stays on screen without its completion, and the answer goes under it
        let coloured = env.colour(&given).unwrap_or_else(|| given.clone());
        let mut shown = String::from("\r\u{1b}[K");
        shown.push_str(&env.prompt());
        shown.push_str(&coloured);
        shown.push_str("\r\n");
        events.push(LineEvent::Draw(shown));
        events.push(LineEvent::Submit(given));
    }

    /// Text written above the line, newlines and all, the line drawn again under it.
    pub(crate) fn write_above(&mut self, text: &str, env: &mut impl LineEnv) -> String {
        let mut shown = String::from("\r\u{1b}[K");
        push_crlf(&mut shown, text);
        shown.push_str(&self.redraw(env));
        shown
    }

    /// The prompt and the line drawn again where the cursor's row is, the caret put where it is in the line.
    ///
    /// A line wider than the terminal shows its end, the part with the caret in it, and everything is counted in cells,
    /// so wide characters take two and the marks that combine none.
    pub(crate) fn redraw(&mut self, env: &mut impl LineEnv) -> String {
        self.suggestion = if self.caret == self.text.len() && !self.text.is_empty() {
            env.complete(&self.text)
        } else {
            None
        };

        let prompt = env.prompt();
        let prompt_width = visible_width(&prompt);
        let room = self.columns.saturating_sub(prompt_width + 1).max(4);
        let (start, end) = if cells(&self.text) > room {
            self.window(room)
        } else {
            (0, self.text.len())
        };
        let shown = &self.text[start..end];
        let shown_width = cells(shown);

        let mut drawn = String::from("\r");
        drawn.push_str(&prompt);
        match env.colour(shown) {
            Some(coloured) => drawn.push_str(&coloured),
            None => drawn.push_str(shown),
        }
        if let Some(suggestion) = self.suggestion()
            && prompt_width + shown_width + 1 < self.columns
        {
            let most = self.columns - prompt_width - shown_width - 1;
            drawn.push_str("\u{1b}[2m");
            drawn.push_str(prefix_of_cells(suggestion, most));
            drawn.push_str("\u{1b}[0m");
        }
        drawn.push_str("\u{1b}[0m\u{1b}[K\r");
        let column = prompt_width + cells(&self.text[start..self.caret.max(start)]);
        if column > 0 {
            drawn.push_str(&format!("\u{1b}[{column}C"));
        }
        drawn
    }

    /// The part of the line that is shown when it is wider than `room` cells: it ends where the caret is or `room` cells
    /// on, whichever is later, and keeps the caret in its last cell at the most.
    fn window(&self, room: usize) -> (usize, usize) {
        let mut start = self.caret;
        let mut used = 0;
        for (at, c) in self.text[..self.caret].char_indices().rev() {
            let width = char_width(c);
            if used + width > room - 1 {
                break;
            }
            used += width;
            start = at;
        }
        // A mark that combines is no beginning
        while start < self.caret {
            match self.text[start..].chars().next() {
                Some(c) if char_width(c) == 0 => start += c.len_utf8(),
                _ => break,
            }
        }

        let mut end = start;
        let mut used = 0;
        for (at, c) in self.text[start..].char_indices() {
            let width = char_width(c);
            if used + width > room {
                break;
            }
            used += width;
            end = start + at + c.len_utf8();
        }
        (start, end.max(self.caret.min(self.text.len())))
    }
}

/// Where the step before `at` starts: the character before it and the marks that combine after that one.
fn previous_step(text: &str, at: usize) -> usize {
    let mut from = at;
    while let Some(c) = text[..from].chars().next_back() {
        from -= c.len_utf8();
        if char_width(c) != 0 {
            break;
        }
    }
    from
}

/// Where the step at `at` ends: the character and the marks that combine after it.
fn next_step(text: &str, at: usize) -> usize {
    let mut to = at;
    if let Some(c) = text[to..].chars().next() {
        to += c.len_utf8();
    }
    while let Some(c) = text[to..].chars().next() {
        if char_width(c) != 0 {
            break;
        }
        to += c.len_utf8();
    }
    to
}

/// What ends a word: a space, or a mark of punctuation.
pub(crate) fn is_break(c: char) -> bool {
    c.is_whitespace() || matches!(c, '.' | '(' | ')' | ',' | '[' | ']' | '{' | '}' | '"')
}

/// How many cells a line of text takes, which has no escape sequences in it.
fn cells(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// The most of a text that fits in `most` cells, whole characters.
fn prefix_of_cells(text: &str, most: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += char_width(c);
        if used > most {
            return &text[..at];
        }
    }
    text
}

/// Text with its newlines as the screen takes them, a carriage return and a line feed.
pub(crate) fn push_crlf(into: &mut String, text: &str) {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                into.push_str("\r\n");
            }
            '\n' => into.push_str("\r\n"),
            other => into.push(other),
        }
    }
}

/// How many cells a text takes, its escape sequences taking none: the sequences that start with a bracket (colours and
/// cursor moves), the strings that end with a bell or `ESC \` (a window title, a link) and any other that is an escape
/// and one character. A wide character takes two cells and a mark that combines none.
pub(crate) fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // Parameters and intermediate bytes, then a final one between `@` and `~`
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if !c.is_control() {
            width += char_width(c);
        }
    }
    width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::line_input::LineInput;

    struct Env {
        prompt: &'static str,
        complete: Option<(&'static str, &'static str)>,
    }

    impl LineEnv for Env {
        fn prompt(&self) -> String {
            self.prompt.to_owned()
        }
        fn complete(&mut self, text: &str) -> Option<String> {
            self.complete
                .filter(|(from, _)| *from == text)
                .map(|(_, to)| to.to_owned())
        }
        fn colour(&mut self, _text: &str) -> Option<String> {
            None
        }
    }

    fn env() -> Env {
        Env {
            prompt: "$ ",
            complete: None,
        }
    }

    /// Feeds bytes, and gives back what was drawn last and what was given.
    fn feed(
        core: &mut LineCore,
        input: &mut LineInput,
        nav: &mut HistoryNav,
        entries: &[String],
        env: &mut Env,
        bytes: &str,
    ) -> (String, Vec<LineEvent>) {
        let mut events = Vec::new();
        for key in input.read(bytes.as_bytes()) {
            let mut view = HistoryView { entries, nav };
            core.key(key, env, &mut view, &mut events);
        }
        let drawn = events
            .iter()
            .rev()
            .find_map(|event| match event {
                LineEvent::Draw(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        (drawn, events)
    }

    #[test]
    fn words_go_by_spaces_and_punctuation_and_never_stand_still() {
        let mut core = LineCore::new(80);
        core.set_text("git commit --amend");
        core.move_word_left();
        assert_eq!(core.caret(), 11);
        core.move_word_left();
        assert_eq!(core.caret(), 4);
        core.move_word_right();
        assert_eq!(core.caret(), 10);
        assert_eq!(core.kill_word(), "commit");
        assert_eq!(core.text(), "git  --amend");

        core.set_text("foo.bar(1, x)");
        let mut seen = Vec::new();
        while core.caret() > 0 {
            core.move_word_left();
            seen.push(core.caret());
        }
        assert_eq!(seen, [12, 11, 9, 8, 7, 4, 3, 0]);
        let mut seen = Vec::new();
        while core.caret() < core.text().len() {
            let before = core.caret();
            core.move_word_right();
            assert!(core.caret() > before);
            seen.push(core.caret());
        }
        assert_eq!(seen.last(), Some(&13));
    }

    #[test]
    fn the_caret_and_deletes_go_by_what_is_shown_in_a_cell() {
        let mut core = LineCore::new(80);
        // e with an acute accent that combines, a wide face, and a plain letter
        core.set_text("e\u{301}😀b");
        assert!(core.backspace());
        assert_eq!(core.text(), "e\u{301}😀");
        core.move_left();
        assert_eq!(core.caret(), "e\u{301}".len());
        core.move_left();
        assert_eq!(core.caret(), 0, "the accent goes with its letter");
        assert!(core.delete());
        assert_eq!(core.text(), "😀");
        assert_eq!(core.caret_chars(), 0);
        core.move_end();
        assert_eq!(core.caret_chars(), 1);
        assert!(!core.delete());
    }

    #[test]
    fn a_line_wider_than_the_terminal_shows_its_end_in_cells() {
        let mut core = LineCore::new(20);
        let mut input = LineInput::new();
        let mut nav = HistoryNav::default();
        let mut env = env();
        let long = format!("{}END", "x".repeat(60));
        let (drawn, _) = feed(&mut core, &mut input, &mut nav, &[], &mut env, &long);
        // room is 20 - 2 - 1 = 17 cells, the caret in the last of them
        assert!(
            drawn.contains(&format!("$ {}END", "x".repeat(13))),
            "{drawn:?}"
        );
        assert!(drawn.ends_with("\u{1b}[18C"), "{drawn:?}");

        // Wide characters take two cells each, which the window counts
        let mut wide = LineCore::new(20);
        wide.set_text(&"日".repeat(30));
        let drawn = wide.redraw(&mut env);
        let shown = drawn
            .trim_start_matches('\r')
            .trim_start_matches("$ ")
            .split('\u{1b}')
            .next()
            .unwrap()
            .to_owned();
        assert!(cells(&shown) <= 17, "{drawn:?}");
        assert!(
            drawn.ends_with(&format!("\u{1b}[{}C", 2 + cells(&shown))),
            "{drawn:?}"
        );
    }

    #[test]
    fn the_completion_is_drawn_dim_and_cut_to_the_room_there_is() {
        let mut core = LineCore::new(10);
        let mut env = Env {
            prompt: "$ ",
            complete: Some(("pr", "intable")),
        };
        let mut input = LineInput::new();
        let mut nav = HistoryNav::default();
        let (drawn, _) = feed(&mut core, &mut input, &mut nav, &[], &mut env, "pr");
        // columns 10, prompt 2, shown 2: five cells are left, the caret's one is kept
        assert!(drawn.contains("\u{1b}[2mintab\u{1b}[0m"), "{drawn:?}");
        assert_eq!(core.suggestion(), Some("intable"));
        assert!(drawn.ends_with("\u{1b}[4C"), "{drawn:?}");

        let (_, events) = feed(&mut core, &mut input, &mut nav, &[], &mut env, "\t");
        assert_eq!(core.text(), "printable");
        assert!(matches!(events.last(), Some(LineEvent::Draw(_))));
    }

    #[test]
    fn history_comes_back_to_what_was_being_typed() {
        let entries = vec!["one".to_owned(), "two".to_owned()];
        let mut core = LineCore::new(80);
        let mut input = LineInput::new();
        let mut nav = HistoryNav::default();
        let mut env = env();
        feed(
            &mut core,
            &mut input,
            &mut nav,
            &entries,
            &mut env,
            "thr\u{1b}[A",
        );
        assert_eq!(core.text(), "two");
        assert_eq!(nav.at(), Some(1));
        feed(
            &mut core, &mut input, &mut nav, &entries, &mut env, "\u{1b}[A",
        );
        assert_eq!(core.text(), "one");
        feed(
            &mut core, &mut input, &mut nav, &entries, &mut env, "\u{1b}[A",
        );
        assert_eq!(core.text(), "one", "nothing before the first");
        feed(
            &mut core,
            &mut input,
            &mut nav,
            &entries,
            &mut env,
            "\u{1b}[B\u{1b}[B",
        );
        assert_eq!(core.text(), "thr");
        assert_eq!(nav.at(), None);
        feed(
            &mut core, &mut input, &mut nav, &entries, &mut env, "\u{1b}[B",
        );
        assert_eq!(core.text(), "thr", "nothing after the line that was typed");

        // Typing in a line brought back makes it the line being typed
        feed(
            &mut core,
            &mut input,
            &mut nav,
            &entries,
            &mut env,
            "\u{1b}[Ax",
        );
        assert_eq!(core.text(), "twox");
        assert_eq!(nav.at(), None);

        // A history that got shorter under the cursor does not index past its end
        let mut nav = HistoryNav {
            at: Some(5),
            saved: "d".to_owned(),
        };
        assert_eq!(nav.step(&entries, "x", false).as_deref(), Some("two"));
    }

    #[test]
    fn control_c_leaves_the_line_with_its_mark_and_control_u_and_w_cut() {
        let mut core = LineCore::new(80);
        let mut input = LineInput::new();
        let mut nav = HistoryNav::default();
        let mut env = env();
        let (_, events) = feed(
            &mut core,
            &mut input,
            &mut nav,
            &[],
            &mut env,
            "rm -rf\u{3}",
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LineEvent::Draw(t) if t == "\r\u{1b}[K$ rm -rf^C\r\n"))
        );
        assert_eq!(events.last(), Some(&LineEvent::Interrupted));
        assert_eq!(core.text(), "");

        feed(
            &mut core,
            &mut input,
            &mut nav,
            &[],
            &mut env,
            "abc def\u{17}",
        );
        assert_eq!(core.text(), "abc ");
        feed(
            &mut core,
            &mut input,
            &mut nav,
            &[],
            &mut env,
            "\u{1b}[Dx\u{15}",
        );
        // Left, a character put in before the last space, and what is before the caret cleared
        assert_eq!(core.text(), " ");
        assert_eq!(core.caret(), 0);
    }

    #[test]
    fn escapes_take_no_room_in_the_prompt() {
        assert_eq!(visible_width("\u{1b}[36mhidl\u{1b}[0m > "), 7);
        assert_eq!(visible_width("\u{1b}]0;a title\u{7}$ "), 2);
        assert_eq!(
            visible_width("\u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\"),
            4
        );
        assert_eq!(visible_width("\u{1b}[38;2;1;2;3m>\u{1b}[0m"), 1);
        assert_eq!(visible_width("日本 é"), 6);
        assert_eq!(visible_width("a\u{1b}"), 1);
    }
}
