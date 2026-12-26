//! Host-contract reference for C# `TerminalHostTests` (Horizon Rust public paths).
//!
//! Scope: only behaviors with real Rust public API in this crate.
//! - `A_shell_says_its_folder_with_osc_7` -> `horizon_terminal::folder_of`
//! - `The_screen_keeps_the_folder_osc_7_said` -> `horizon_terminal::Terminal::{feed_str, working_directory}`
//!
//! Existing session/profile parity tests are mapped (not duplicated) in:
//! - `crates/horizon-terminal/tests/profile_sessions.rs`
//!   (`a_sessions_file_reads_back_as_the_object_it_declares`,
//!    `a_snapshot_matches_every_persisted_tab_and_pane_field`)
//!
//! Absent C# host features (hooks, allocation perf of session matching) are documented in
//! `docs/coverage/terminal-host-reference.md`.

use horizon_terminal::{Terminal, folder_of};

#[test]
fn a_shell_says_its_folder_with_osc_7() {
    let cases = [
        ("file://host/C:/Users/bogz/source", Some("C:\\Users\\bogz\\source")),
        ("file:///home/bogz/my%20folder", Some("/home/bogz/my folder")),
        ("file://machine/tmp", Some("/tmp")),
        ("http://example.com/x", None),
    ];

    for (url, expected) in cases {
        assert_eq!(
            expected,
            folder_of(url).as_deref(),
            "OSC 7 folder parse mismatch for {url}"
        );
    }
}

#[test]
fn the_screen_keeps_the_folder_osc_7_said() {
    let mut terminal = Terminal::new(20, 4);
    assert_eq!(None, terminal.working_directory());

    terminal.feed_str("\u{001b}]7;file://box/C:/work\u{001b}\\");
    assert_eq!(Some("C:\\work"), terminal.working_directory());

    terminal.feed_str("\u{001b}]7;not a url\u{0007}");
    assert_eq!(
        Some("C:\\work"),
        terminal.working_directory(),
        "invalid OSC 7 must not replace a previously accepted working directory"
    );
}
