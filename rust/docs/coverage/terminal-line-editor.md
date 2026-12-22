# Terminal line editor and widget integration (Phase 1)

What the Rust port does for the interactive line, how it is proven against the C# tests, and where it differs on
purpose.

## Shape

One line-processing core serves both users of a typed line:

| Piece | File | Role |
|---|---|---|
| `LineInput` / `LineKey` | `crates/horizon-terminal/src/program/line_input.rs` | Decodes bytes into keys. Chunk-safe: a read may end inside an escape sequence or a UTF-8 character. `tick(dt)` releases a lone ESC after `ESCAPE_WAIT` (0.25 s). |
| `LineCore` | `crates/horizon-terminal/src/program/line_core.rs` | Text, caret, viewport, ghost suggestion, history navigation, Ctrl-W/U/C, Tab, drawing. Pure: it returns `LineEvent::{Draw, Submit, Interrupted}`. |
| `LineProgram<H: LineHost>` | `crates/horizon-terminal/src/program.rs` | A `TerminalProgram` over a host (prompt, line given, completion, colouring). The HIDL REPL is such a host. |
| `LineEditor` | `crates/horizon-terminal/src/features.rs` | The older editor API (`text`, `cursor`, `insert_*`, `move_*`, `kill_*`, history) kept, now over the same core, plus `input(&[u8], ...)` returning `LineEditorAction::{Write, Submit, Interrupt}`. |
| `HidlHost` | `crates/horizon-terminal/src/hidl/repl.rs` | The HIDL REPL host (feature `hidl`). `LineHost::interrupted` clears a statement that waits for its bracket. |
| `EmulatorSource` | `crates/horizon-ui/src/terminal_widget/emulator.rs` | The widget's screen. Marks and blocks are `horizon_terminal::line_syntax::BlockTracker`'s alone (single source of truth); the emulator forwards events, relocates marks on reflow and keeps a millisecond clock for late marks. |
| `TerminalWidget` | `crates/horizon-ui/src/terminal_widget.rs` and children | Feeds keys to an attached program as bytes (`send_to_transport`), reads the line typed after the prompt for colouring and completion, and answers redraw requests. |

The parser is separate from the screen stream: `LineInput` decodes what keys send to a program, the emulator parses
what a program writes to the screen. They share nothing but `char_width`.

## C# evidence

C# sources read: `Horizon.Terminal/Hosting/TerminalLineEditor.cs`, `TerminalHidlRepl.cs`, `TerminalHistory.cs`; tests
`Horizon.Tests/UI/TerminalLineEditorTests.cs`, `TerminalIdlePaintTests.cs`, `TerminalLineTests.cs`.

CSV rows: `$CARGO_TARGET_DIR\manual-next\owner10.csv` (15 rows, `read+executed`, strength `partial` throughout, because
the Rust tests drive the same sequences through different hosts and some assertions differ on purpose, see below).

| C# test | Rust test |
|---|---|
| `TerminalLineEditorTests.What_is_typed_is_on_the_line_after_the_prompt` | `reference_line_editor::what_is_typed_is_on_the_line_after_the_prompt` |
| `...The_caret_moves_and_the_line_is_edited_where_it_is` | `reference_line_editor::the_caret_moves_and_the_line_is_edited_where_it_is` |
| `...Control_and_the_arrows_go_by_words_and_control_w_takes_one_off` | `reference_line_editor::control_and_the_arrows_go_by_words_and_control_w_takes_one_off` |
| `...Return_hands_the_line_over_and_the_prompt_comes_again` | `reference_line_editor::return_hands_the_line_over_and_the_prompt_comes_again` |
| `...Up_and_down_go_through_what_was_given` | `reference_line_editor::up_and_down_go_through_what_was_given` |
| `...A_completion_is_shown_dim_and_tab_takes_it` | `reference_line_editor::a_completion_is_shown_dim_and_tab_takes_it` |
| `...Control_c_gives_the_line_up_and_control_u_clears_it` | `reference_line_editor::control_c_gives_the_line_up_and_control_u_clears_it` |
| `...A_line_wider_than_the_terminal_shows_the_end_with_the_caret` | `reference_line_editor::a_line_wider_than_the_terminal_shows_the_end_with_the_caret` |
| `...Escape_sequences_take_no_room_in_the_prompt` | `reference_line_editor::escape_sequences_take_no_room_in_the_prompt` |
| `...The_repl_runs_hidl_and_writes_its_value` | `hidl::repl::tests::the_prompt_is_drawn_and_a_line_is_echoed_coloured_before_its_value` (feature `hidl`) |
| `...The_repl_completes_the_names_it_knows_and_exit_ends_it` | `hidl::repl::tests::the_names_it_knows_are_completed_dim_and_tab_takes_them`, `exit_ends_the_program_cleanly_whatever_follows_it` (feature `hidl`) |
| `...The_repl_colours_hidl_with_the_terminal_colours` | `hidl::repl::tests::the_repl_colours_hidl_with_the_terminal_colours` (feature `hidl`) |
| `TerminalIdlePaintTests.Only_blink_transitions_change_an_idle_focused_terminal` (crosswalk #36) | `terminal_widget::program_tests::only_blink_transitions_change_an_idle_focused_pane` |
| `TerminalIdlePaintTests.An_unfocused_terminal_does_not_change_when_its_blink_clock_advances` (#37) | `terminal_widget::program_tests::an_unfocused_pane_does_not_change_when_its_blink_clock_advances` |
| `TerminalLineTests.A_view_colours_the_line_typed_after_the_prompt_and_nothing_else` (#61) | `terminal_widget::program_tests::the_line_typed_after_the_prompt_is_coloured_and_nothing_else`, with `an_idle_pane_does_not_colour_the_same_line_again` |

The `reference_line_editor` tests run `LineEditor::input` into a real `Terminal` and read the screen back (`row_at`,
`cursor_x/y`, cell `Attributes::DIM`). The widget tests in `program_tests.rs` run a `LineProgram` in a real
`TerminalWidget`, with keys delivered as events and as split byte writes.

### Idle behaviour (rows 36, 37 and 61)

- A cursor that blinks to no purpose (unfocused, or steady) asks for no redraw and no later call. A focused blinking
  cursor asks at each `BLINK` and not between. No fix was needed in the widget's tick; the tests now pin it.
- A program that is waiting draws nothing on a tick (`an_idle_program_asks_for_nothing_to_be_painted`).
- The typed line is coloured again only when its signature (text, row, column, colourer version, folder) changes.
  `an_idle_pane_does_not_colour_the_same_line_again` ticks 50 times and counts one call to the colourer. The
  colourer there is a counting stub, because `ShellLineColourer` reads the file system, which these tests don't do;
  its classification parity belongs to the intellisense rows.
- `paint_marks` reads the blocks cached at refresh instead of building a `Vec` of them at each paint.
- The tracker's clock: `features_tick` passes the pane's clock in milliseconds to `EmulatorSource::sync_blocks`, which
  does nothing until a mark was seen. `TerminalWidget::set_late_marks(true)` is for a ConPTY transport
  (`late_marks_settle_on_the_clock_of_the_pane`).
- OSC 52: a program sets the clipboard only after `set_allow_clipboard(true)`; the text goes to the frame's context
  and is read back in the test with `take_clipboard`, never the system's clipboard
  (`a_program_sets_the_clipboard_only_when_allowed`).

## Differences from the C# that are on purpose

1. **Word motion never stands still.** The C# moves by word with a rule that gets stuck on punctuation (`foo.bar(`):
   the caret does not move. Here every word key moves the caret, to the next boundary between a letter/digit run and
   the rest. Test: `the_word_keys_do_not_stand_still_on_punctuation`, and `line_core` unit tests with the sequence
   `[12, 11, 9, 8, 7, 4, 3, 0]` for `foo.bar(1, x)`.
2. **Caret and delete step by a whole character with the marks that follow it, and geometry is in cells.** A letter
   with a combining accent is one step; a wide character is two cells. The C# counts UTF-16 units. Tests:
   `the_caret_and_the_screen_count_wide_characters_in_two_cells`, `wide_unicode_caret_moves_by_char_boundaries`.
3. **A lone ESC is the Escape key** after 0.25 s (`LineInput::tick`), and ESC plus another character is an alt key of
   that character, with nothing swallowed. An ESC inside a half sequence restarts the sequence. The C# waits for more
   bytes. Test: `a_lone_escape_is_the_escape_key_and_the_next_key_is_not_lost`.
4. **Invalid UTF-8** becomes U+FFFD and a character split between reads is put together. Test:
   `what_is_typed_is_the_same_cut_into_reads_anywhere`.
5. **`visible_width` handles OSC strings** (either terminator) and a CSI by its final byte 0x40 to 0x7e, so prompts
   with hyperlinks and titles measure right.
6. **History lines are trimmed** as `TerminalHistory.Add` does (the Rust `TerminalHistory::push` still trims only CR
   and LF; `LineProgram::remember` trims the rest). Which history a host loads and saves is another owner's.
7. **Ctrl-C prints one `^C`** and the caller draws the prompt; the C# drew the line twice. The new default hook
   `LineHost::interrupted` lets a host drop state; the HIDL REPL gives up a statement that waited for its bracket
   (the C# left it pending, which meant the next line was joined to it). Tests: `control_c_gives_the_line_up_and_control_u_clears_it`,
   `control_c_gives_up_a_statement_that_waits_for_its_bracket`.
8. **No Ctrl-D**, as the C# has none.
9. **Marks.** The pane's blocks are the tracker's. Its D mark puts the exit code on the last prompt, even one that has
   an exit already, as the C# does; the old Rust emulator put it on the last block without an exit.

## Gaps

- **The HIDL REPL is not driven through the horizon-ui widget.** `horizon-ui` does not turn on `horizon-terminal`'s
  `hidl` feature, so the widget tests use a `LineProgram` over a plain host (the same line editor and the same
  `attach_program` path the gallery uses with `hidl_repl()`). The REPL itself is proven in `horizon-terminal` with
  `--features hidl`. With `terminal-hidl` on, `plugin_host.rs` is registered in `terminal_widget.rs`; it was not built
  by this work.
- **ConPTY late marks** are tested on the tracker's clock only; no real ConPTY, pty or shell is spawned.
- **`BlockTracker::settle` on a key and `guess_prompt` on Return** are exposed (`EmulatorSource::guess_prompt`) but
  not called by the pane yet; the pane doesn't know a shell that never says its marks.
- **Screen clears.** `BlockTracker::sync` already forgets marks of rows that are blank above the last prompt, and
  `EmulatorSource::feed` runs it after every feed once a mark was seen, so clearing needs no extra call from the pane.
  `BlockTracker::mark_cleared` (an `ESC [ 2J` seen) needs the emulator to say it; that is the VT owner's event.
- **The strength is `partial` everywhere** (not `exact`) for the reasons in the list above.
- Wasm: native and `wasm32-unknown-unknown` source checks pass for `horizon-terminal` (`--features hidl`, lib and
  `reference_line_editor`) and for `horizon-ui` lib in test mode. `cargo check --tests` for `horizon-ui` as a whole
  fails in another owner's file (`tests/virtual_stack_reference.rs`), which is outside this scope.

## Commands (Cargo target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `--locked`, 2 jobs, non-incremental)

- `cargo test -p horizon-terminal --lib --test reference_line_editor`: 111 lib passed, 18 passed (`final-term-default.log`).
- `cargo test -p horizon-terminal --features hidl --lib --test reference_line_editor`: 130 lib passed, 18 passed (`final-term-hidl.log`).
- `cargo test -p horizon-ui --lib terminal_widget`: 67 passed (`ui-widget-final.log`).
- `cargo check -p horizon-terminal --features hidl --lib --test reference_line_editor --target wasm32-unknown-unknown`: ok (`final-wasm-term.log`).
- `cargo check -p horizon-ui --lib --profile test --target wasm32-unknown-unknown` and `cargo rustc -p horizon-ui --lib --profile check --target wasm32-unknown-unknown -- --test --emit=metadata`: ok (`final-wasm-ui.log`, `final-wasm-ui-test.log`).
