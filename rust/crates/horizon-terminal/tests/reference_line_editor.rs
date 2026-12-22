//! The line editor, as the C# `TerminalLineEditorTests` feed it: the bytes keys send go in, and what the screen shows is
//! read back off a real emulator ([`Terminal`]), so the prompt, the caret and the dim completion are what a person
//! would see and not a string the editor says it drew. The first four tests are the editing calls the editor has always
//! had, and they stay.

use horizon_terminal::features::{HistoryCursor, LineEditor, LineEditorAction, TerminalHistory};
use horizon_terminal::{Attributes, Terminal};

#[test]
fn line_editor_insert_caret_and_delete() {
    let mut ed = LineEditor::new();
    ed.insert_str("helo");
    ed.move_left();
    ed.insert_str("l");
    assert_eq!(ed.text(), "hello");
    // cursor is after inserted "l" (before "o"), not at end
    assert_eq!(ed.cursor(), "hell".len());

    ed.move_home();
    ed.delete();
    assert_eq!(ed.text(), "ello");

    ed.move_end();
    assert!(ed.backspace());
    assert!(ed.backspace());
    assert_eq!(ed.text(), "el");
}

#[test]
fn line_editor_word_moves_and_kills() {
    let mut ed = LineEditor::new();
    ed.set_text("git commit --amend");
    let end = ed.cursor();
    ed.move_word_left();
    let at_amend = ed.cursor();
    assert!(at_amend < end && at_amend > "git commit ".len() - 2);
    ed.move_word_left();
    let at_commit = ed.cursor();
    assert!(at_commit < at_amend);
    ed.move_word_right();
    let after_commit = ed.cursor();
    assert!(after_commit > at_commit && after_commit <= at_amend);

    let mut ed2 = LineEditor::new();
    ed2.set_text("git commit --amend");
    ed2.move_word_left(); // into --amend
    ed2.move_word_left(); // into commit
    let removed = ed2.kill_to_start();
    assert!(removed.starts_with("git"));
    assert!(ed2.text().ends_with("--amend"));
    assert_eq!(format!("{removed}{}", ed2.text()), "git commit --amend");
}

#[test]
fn history_cursor_up_down_preserves_draft() {
    let mut history = TerminalHistory::new(100);
    history.push("one");
    history.push("two");
    let mut ed = LineEditor::new();
    let mut cur = HistoryCursor::default();
    ed.set_text("thr");

    assert!(ed.history_up(&history, &mut cur));
    assert_eq!(ed.text(), "two");
    assert!(ed.history_up(&history, &mut cur));
    assert_eq!(ed.text(), "one");
    assert!(ed.history_down(&history, &mut cur));
    assert_eq!(ed.text(), "two");
    assert!(ed.history_down(&history, &mut cur));
    assert_eq!(ed.text(), "thr");
}

#[test]
fn wide_unicode_caret_moves_by_char_boundaries() {
    let mut ed = LineEditor::new();
    ed.insert_str("a😀b");
    assert_eq!(ed.text().chars().count(), 3);
    ed.move_left(); // before b
    ed.move_left(); // before 😀
    ed.delete(); // delete 😀
    assert_eq!(ed.text(), "ab");
    ed.move_home();
    ed.move_right();
    assert_eq!(ed.cursor(), "a".len());
}

/// An editor on a screen of its own, and what it was asked and told.
struct Pane {
    screen: Terminal,
    editor: LineEditor,
    history: TerminalHistory,
    cursor: HistoryCursor,
    complete: fn(&str) -> Option<String>,
    given: Vec<String>,
    interrupts: usize,
    answer: Option<fn(&str) -> String>,
}

fn nothing(_: &str) -> Option<String> {
    None
}

impl Pane {
    fn new() -> Self {
        Self::with(80, nothing)
    }

    fn with(columns: usize, complete: fn(&str) -> Option<String>) -> Self {
        let mut editor = LineEditor::new();
        editor.set_prompt("$ ");
        editor.set_columns(columns);
        let mut pane = Self {
            screen: Terminal::new(columns, 24),
            editor,
            history: TerminalHistory::new(100),
            cursor: HistoryCursor::default(),
            complete,
            given: Vec::new(),
            interrupts: 0,
            answer: None,
        };
        let first = pane.editor.redraw(pane.complete, |_| None);
        pane.screen.feed_str(&first);
        pane
    }

    /// Keys that arrive as one read.
    fn keys(&mut self, bytes: &str) {
        self.bytes(bytes.as_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        let actions = self.editor.input(
            bytes,
            &mut self.history,
            &mut self.cursor,
            self.complete,
            |_| None,
        );
        for action in actions {
            match action {
                LineEditorAction::Write(text) => self.screen.feed_str(&text),
                LineEditorAction::Submit(line) => {
                    if let Some(answer) = self.answer {
                        let said = answer(&line);
                        let shown = self.editor.write(&said, self.complete, |_| None);
                        self.screen.feed_str(&shown);
                    }
                    self.given.push(line);
                }
                LineEditorAction::Interrupt => self.interrupts += 1,
            }
        }
    }

    fn cursor_row(&self) -> String {
        self.screen
            .row_at(self.screen.cursor_y())
            .map(|row| row.text().trim_end().to_owned())
            .unwrap_or_default()
    }
}

#[test]
fn what_is_typed_is_on_the_line_after_the_prompt() {
    let mut pane = Pane::new();
    pane.keys("hello");
    assert_eq!(pane.cursor_row(), "$ hello");
    assert_eq!(pane.screen.cursor_x(), 7);
}

#[test]
fn the_caret_moves_and_the_line_is_edited_where_it_is() {
    let mut pane = Pane::new();
    pane.keys("helo");
    pane.keys("\u{1b}[D");
    pane.keys("l");
    assert_eq!(pane.editor.text(), "hello");

    pane.keys("\u{1b}[H");
    pane.keys("\u{1b}[3~");
    assert_eq!(pane.editor.text(), "ello");

    pane.keys("\u{1b}[F\u{7f}\u{7f}");
    assert_eq!(pane.editor.text(), "el");
    assert_eq!(pane.cursor_row(), "$ el");
}

#[test]
fn control_and_the_arrows_go_by_words_and_control_w_takes_one_off() {
    let mut pane = Pane::new();
    pane.keys("git commit --amend");
    pane.keys("\u{1b}[1;5D");
    assert_eq!(pane.editor.cursor(), 11);
    pane.keys("\u{1b}[1;5D");
    assert_eq!(pane.editor.cursor(), 4);
    pane.keys("\u{1b}[1;5C");
    assert_eq!(pane.editor.cursor(), 10);
    pane.keys("\u{17}");
    assert_eq!(pane.editor.text(), "git  --amend");
}

#[test]
fn return_hands_the_line_over_and_the_prompt_comes_again() {
    let mut pane = Pane::new();
    pane.answer = Some(|line| format!("you said {line}\n"));
    pane.keys("ping\r");
    assert_eq!(pane.given, ["ping"]);
    let screen = pane.screen.text();
    assert!(screen.contains("$ ping"), "{screen:?}");
    assert!(screen.contains("you said ping"), "{screen:?}");
    assert_eq!(pane.cursor_row(), "$");
    assert_eq!(pane.editor.text(), "");
    assert_eq!(pane.history.entries(), ["ping"]);
}

#[test]
fn up_and_down_go_through_what_was_given() {
    let mut pane = Pane::new();
    pane.keys("one\rtwo\r");
    pane.keys("thr");
    pane.keys("\u{1b}[A");
    assert_eq!(pane.editor.text(), "two");
    pane.keys("\u{1b}[A");
    assert_eq!(pane.editor.text(), "one");
    pane.keys("\u{1b}[B\u{1b}[B");
    assert_eq!(pane.editor.text(), "thr");
    assert_eq!(pane.cursor_row(), "$ thr");
}

#[test]
fn a_completion_is_shown_dim_and_tab_takes_it() {
    let mut pane = Pane::with(80, |text| {
        ("print".starts_with(text) && text.len() < 5).then(|| "print"[text.len()..].to_owned())
    });
    pane.keys("pr");
    assert_eq!(pane.cursor_row(), "$ print");
    assert_eq!(pane.screen.cursor_x(), 4);
    let y = pane.screen.cursor_y();
    assert!(pane.screen.cell(4, y).unwrap().style.has(Attributes::DIM));
    assert!(!pane.screen.cell(3, y).unwrap().style.has(Attributes::DIM));
    assert_eq!(pane.editor.suggestion(), Some("int"));

    pane.keys("\t");
    assert_eq!(pane.editor.text(), "print");
    assert_eq!(pane.screen.cursor_x(), 7);
    assert_eq!(pane.editor.suggestion(), None);
}

#[test]
fn control_c_gives_the_line_up_and_control_u_clears_it() {
    let mut pane = Pane::new();
    pane.keys("rm -rf");
    pane.keys("\u{3}");
    assert_eq!(pane.editor.text(), "");
    assert!(pane.screen.text().contains("rm -rf^C"));
    assert_eq!(pane.interrupts, 1);
    assert!(pane.given.is_empty(), "a line given up is not given");
    assert_eq!(pane.cursor_row(), "$");

    pane.keys("abc\u{15}");
    assert_eq!(pane.editor.text(), "");
}

#[test]
fn a_line_wider_than_the_terminal_shows_the_end_with_the_caret() {
    let mut pane = Pane::new();
    pane.keys(&format!("{}END", "x".repeat(100)));
    let row = pane.cursor_row();
    assert!(row.ends_with("END"), "{row:?}");
    assert!(row.chars().count() <= 80);
    assert_eq!(pane.screen.cursor_x(), row.chars().count());
    // Every row but the one the line is on is empty: it did not wrap
    assert_eq!(pane.screen.cursor_y(), 0);
}

#[test]
fn escape_sequences_take_no_room_in_the_prompt() {
    assert_eq!(LineEditor::visible_length("\u{1b}[36mhidl\u{1b}[0m > "), 7);

    let mut ed = LineEditor::new();
    ed.set_prompt("\u{1b}[36mhidl\u{1b}[0m > ");
    let mut screen = Terminal::new(80, 3);
    screen.feed_str(&ed.redraw(|_| None, |_| None));
    assert_eq!(screen.cursor_x(), 7);
}

#[test]
fn what_is_typed_is_the_same_cut_into_reads_anywhere() {
    let script = "caf\u{e9} \u{65e5}\u{672c} go\u{1b}[D\u{1b}[1;5Dx\u{1b}[3~\u{7f}\u{1b}[F!";
    let mut whole = Pane::new();
    whole.keys(script);

    for size in 1..script.len() {
        let mut pane = Pane::new();
        for part in script.as_bytes().chunks(size) {
            pane.bytes(part);
        }
        assert_eq!(pane.editor.text(), whole.editor.text(), "reads of {size}");
        assert_eq!(
            pane.editor.cursor(),
            whole.editor.cursor(),
            "reads of {size}"
        );
        assert_eq!(pane.cursor_row(), whole.cursor_row(), "reads of {size}");
    }
}

#[test]
fn the_caret_and_the_screen_count_wide_characters_in_two_cells() {
    let mut pane = Pane::new();
    pane.keys("日本語");
    // A prompt of two cells and three characters of two
    assert_eq!(pane.screen.cursor_x(), 8);
    pane.keys("\u{1b}[D");
    assert_eq!(pane.screen.cursor_x(), 6);
    pane.keys("\u{7f}");
    assert_eq!(pane.editor.text(), "日語");
    assert_eq!(pane.screen.cursor_x(), 4);
    assert_eq!(pane.cursor_row(), "$ 日語");

    // One keypress deletes a letter with the accent that combines after it
    let mut accents = Pane::new();
    accents.keys("ae\u{301}");
    accents.keys("\u{7f}");
    assert_eq!(accents.editor.text(), "a");
    assert_eq!(accents.screen.cursor_x(), 3);

    // A line of wide characters wider than the terminal still fits it and keeps the caret in view
    let mut narrow = Pane::with(20, nothing);
    narrow.keys(&"日".repeat(30));
    assert!(narrow.screen.cursor_x() < 20);
    assert_eq!(narrow.screen.cursor_y(), 0);
}

#[test]
fn the_word_keys_do_not_stand_still_on_punctuation() {
    let mut ed = LineEditor::new();
    ed.set_text("foo.bar(1)");
    let mut at = ed.cursor();
    for _ in 0..10 {
        ed.move_word_left();
        assert!(ed.cursor() < at || at == 0);
        at = ed.cursor();
    }
    assert_eq!(ed.cursor(), 0);
}

#[test]
fn a_lone_escape_is_the_escape_key_and_the_next_key_is_not_lost() {
    let mut pane = Pane::new();
    pane.keys("\u{1b}");
    pane.editor.tick(0.5);
    pane.keys("x");
    assert_eq!(pane.editor.text(), "x");
}

#[test]
fn the_prompt_can_change_between_lines() {
    let mut pane = Pane::new();
    pane.keys("a");
    pane.editor.set_prompt("... ");
    let shown = pane.editor.redraw(nothing, |_| None);
    pane.screen.feed_str(&shown);
    assert_eq!(pane.cursor_row(), "... a");
    assert_eq!(pane.screen.cursor_x(), 5);
    assert_eq!(pane.editor.prompt(), "... ");
}
