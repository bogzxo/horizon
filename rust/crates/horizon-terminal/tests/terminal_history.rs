//! The history of the lines run, the store and the cursor the arrows move, no window and no shell: the C#
//! `TerminalHistoryTests`, over the shared `features::TerminalHistory` and its `HistoryCursor`.

use std::path::PathBuf;

use horizon_terminal::features::{HistoryCursor, LineEditor, TerminalHistory};
use horizon_terminal::history::{
    DEFAULT_LIMIT, HistoryStore, TerminalHistoryExt, lines_of, split_lines, text_of,
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("terminal-history");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn run_of(history: &TerminalHistory) -> Vec<&str> {
    history.entries().iter().map(String::as_str).collect()
}

#[test]
fn a_blank_line_and_the_same_line_twice_are_kept_once() {
    let mut history = TerminalHistory::new(DEFAULT_LIMIT);
    assert!(history.add("git status"));
    assert!(!history.add("git status"));
    assert!(!history.add("   "));
    assert!(history.add("  dir  "));
    assert!(history.add("git status"));
    assert_eq!(run_of(&history), ["git status", "dir", "git status"]);
}

#[test]
fn a_line_is_looked_at_trimmed_whatever_the_blanks_are() {
    let mut history = TerminalHistory::new(10);
    assert!(history.add("\tls -la\r\n"));
    assert!(!history.add("ls -la   "));
    assert!(!history.add(""));
    assert!(!history.add("\r\n"));
    assert!(!history.add("\u{a0}\u{2003}"), "blank is blank in every script, as C# `Trim` has it");
    assert!(history.add("echo  two  spaces"), "inside a line is left as it is");
    assert_eq!(run_of(&history), ["ls -la", "echo  two  spaces"]);
}

#[test]
fn the_oldest_lines_go_past_the_limit() {
    let mut history = TerminalHistory::new(3);
    for line in ["a", "b", "c", "d", "e"] {
        history.add(line);
    }
    assert_eq!(run_of(&history), ["c", "d", "e"]);
    history.set_limit(2);
    assert_eq!(run_of(&history), ["d", "e"]);
}

#[test]
fn up_goes_back_and_down_comes_back_to_what_was_being_typed() {
    let mut history = TerminalHistory::new(DEFAULT_LIMIT);
    history.add("one");
    history.add("two");
    let mut editor = LineEditor::new();
    let mut cursor = HistoryCursor::default();
    editor.set_text("half typed");

    assert!(editor.history_up(&history, &mut cursor));
    assert_eq!(editor.text(), "two");
    assert!(editor.history_up(&history, &mut cursor));
    assert_eq!(editor.text(), "one");
    assert!(!editor.history_up(&history, &mut cursor), "nothing older");
    assert_eq!(editor.text(), "one");
    assert!(editor.history_down(&history, &mut cursor));
    assert_eq!(editor.text(), "two");
    assert!(editor.history_down(&history, &mut cursor));
    assert_eq!(editor.text(), "half typed");
    assert!(!editor.history_down(&history, &mut cursor), "nothing newer than what was typed");

    cursor.reset();
    editor.set_text("");
    assert!(editor.history_up(&history, &mut cursor));
    assert_eq!(editor.text(), "two");
}

#[test]
fn an_empty_history_has_nothing_for_the_arrows() {
    let history = TerminalHistory::new(DEFAULT_LIMIT);
    let mut editor = LineEditor::new();
    let mut cursor = HistoryCursor::default();
    editor.set_text("anything");
    assert!(!editor.history_up(&history, &mut cursor));
    assert_eq!(editor.text(), "anything");
    assert_eq!(cursor.index(), None);
}

#[test]
fn it_is_kept_in_its_file_and_read_back() {
    let file = scratch("kept.txt");
    let _ = std::fs::remove_file(&file);

    let mut history = HistoryStore::new(Some(file.clone()), DEFAULT_LIMIT);
    assert!(history.add("cd projects"));
    assert!(history.add("dotnet build"));
    assert!(!history.add("dotnet build"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "cd projects\ndotnet build\n");

    let mut again = HistoryStore::new(Some(file.clone()), DEFAULT_LIMIT);
    assert_eq!(again.lines(), ["cd projects", "dotnet build"]);

    again.clear();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    assert!(again.is_empty());
    assert_eq!(again.last_error(), None);
    let _ = std::fs::remove_file(&file);
}

#[test]
fn the_file_is_read_when_it_is_first_needed_when_it_is_left_until_then() {
    let file = scratch("deferred.txt");
    std::fs::write(&file, "first\nsecond\n").unwrap();

    let mut history = HistoryStore::deferred(Some(file.clone()), DEFAULT_LIMIT);
    assert!(!history.is_loaded());
    // The file changing before it is first read is what is read
    std::fs::write(&file, "first\nsecond\nthird\n").unwrap();
    assert_eq!(history.len(), 3);
    assert!(history.is_loaded());
    // And not again
    std::fs::write(&file, "other\n").unwrap();
    assert_eq!(history.lines(), ["first", "second", "third"]);

    // Adding to one that was left is adding to what the file has
    std::fs::write(&file, "kept\n").unwrap();
    let mut left = HistoryStore::deferred(Some(file.clone()), DEFAULT_LIMIT);
    assert!(left.add("new"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\nnew\n");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn a_file_is_read_by_its_lines_whatever_ends_them_and_each_is_added_as_a_line_is() {
    let file = scratch("lines.txt");
    std::fs::write(&file, "  a  \r\nb\rb\n\n \nc\r\nc\nd").unwrap();
    let mut history = TerminalHistory::new(DEFAULT_LIMIT);
    assert_eq!(history.load_path(&file).unwrap(), 4);
    assert_eq!(run_of(&history), ["a", "b", "c", "d"]);

    let mut small = TerminalHistory::new(2);
    small.load_path(&file).unwrap();
    assert_eq!(run_of(&small), ["c", "d"]);
    let _ = std::fs::remove_file(&file);
}

#[test]
fn lines_split_the_way_a_file_of_them_is_read() {
    assert_eq!(split_lines("").count(), 0);
    assert_eq!(split_lines("a").collect::<Vec<_>>(), ["a"]);
    assert_eq!(split_lines("a\n").collect::<Vec<_>>(), ["a"]);
    assert_eq!(split_lines("a\n\nb").collect::<Vec<_>>(), ["a", "", "b"]);
    assert_eq!(split_lines("a\r\nb\rc\n").collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(split_lines("\r\n\r\n").collect::<Vec<_>>(), ["", ""]);
    assert_eq!(split_lines("é\r日本").collect::<Vec<_>>(), ["é", "日本"]);
}

#[test]
fn a_missing_file_is_no_history_and_one_that_cannot_be_read_says_so_and_goes_on() {
    let missing = scratch("never-written.txt");
    let _ = std::fs::remove_file(&missing);
    let mut history = HistoryStore::new(Some(missing.clone()), DEFAULT_LIMIT);
    assert!(history.is_empty());
    assert_eq!(history.last_error(), None);
    assert!(!missing.exists(), "reading does not make the file");

    // A folder where the file should be: not a history, and the run goes on with the lines it is given
    let folder = scratch("a-folder.txt");
    std::fs::create_dir_all(&folder).unwrap();
    let mut history = HistoryStore::new(Some(folder.clone()), DEFAULT_LIMIT);
    assert!(history.is_empty());
    assert!(history.last_error().is_some());
    assert!(history.add("still kept for the run"));
    assert_eq!(history.lines(), ["still kept for the run"]);
    assert!(history.last_error().is_some(), "and it could not be written");
    let _ = std::fs::remove_dir(&folder);
}

#[test]
fn a_history_with_no_path_is_never_written_and_is_loaded() {
    let mut history = HistoryStore::new(None, 5);
    assert!(history.is_loaded());
    assert_eq!(history.path(), None);
    assert!(history.add("x"));
    history.save();
    history.clear();
    assert!(history.is_empty());
    assert_eq!(history.last_error(), None);
}

#[test]
fn many_lines_can_be_added_and_written_once() {
    let file = scratch("batch.txt");
    let _ = std::fs::remove_file(&file);
    let mut history = HistoryStore::new(Some(file.clone()), DEFAULT_LIMIT);
    for line in ["a", "b", "b", "c"] {
        history.add_saving(line, false);
    }
    assert!(!file.exists(), "nothing written until asked");
    history.save();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "a\nb\nc\n");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn text_streams_and_writers_are_the_same_history_as_a_file() {
    let mut history = TerminalHistory::new(DEFAULT_LIMIT);
    let bytes = b"ls\r\n\xff bad \xfe\nls\n";
    assert_eq!(history.load_reader(&bytes[..]).unwrap(), 3);
    assert_eq!(
        run_of(&history),
        ["ls", "\u{fffd} bad \u{fffd}", "ls"],
        "what is not UTF-8 is what a lossy read makes of it"
    );

    let mut written = Vec::new();
    history.write_to(&mut written).unwrap();
    assert_eq!(String::from_utf8(written).unwrap(), history.to_text());
    assert_eq!(history.to_text(), "ls\n\u{fffd} bad \u{fffd}\nls\n");

    let mut round = TerminalHistory::new(DEFAULT_LIMIT);
    round.load_text(&history.to_text());
    assert_eq!(round.entries(), history.entries());
    assert_eq!(text_of::<&str>(&[]), "");
}

#[test]
fn the_lines_a_text_says_are_a_history_for_a_program_that_keeps_its_own() {
    assert_eq!(lines_of("a\n\n a \nb\nb\nc\n", 2), ["b", "c"]);
    assert_eq!(lines_of("", 5), Vec::<String>::new());
    assert_eq!(lines_of("a\nb", 0), ["b"], "a limit of none is a limit of one, as the shared model has it");
}

#[test]
fn the_store_steps_the_arrows_with_the_shared_cursor() {
    let mut store = HistoryStore::new(None, DEFAULT_LIMIT);
    store.add("one");
    store.add("two");
    let mut editor = LineEditor::new();
    let mut cursor = HistoryCursor::default();
    editor.set_text("typing");
    assert!(store.step_up(&mut editor, &mut cursor));
    assert_eq!(editor.text(), "two");
    assert!(store.step_down(&mut editor, &mut cursor));
    assert_eq!(editor.text(), "typing");
}
