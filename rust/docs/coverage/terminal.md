# Terminal features coverage (phase 1, blocker 7)

Written 2026-12-20. This note covers the terminal features that `docs/coverage/phase1.md` listed as having no Rust code: dropped paths, smart blocks, ligatures and the minimap. It records what the C# does, where the Rust is, how the two differ on purpose, which checks were run and what is still open. Nothing here was executed as a test, an app or a build: only `rustfmt` and `cargo check` were run, as the assignment says.

## What was ported

| C# source | C# evidence | Rust |
| --- | --- | --- |
| `Horizon.Terminal/TerminalDroppedPaths.cs` | `Horizon.Tests/UI/TerminalDroppedPathsTests.cs`, Dusk `DuskScene.FileDrop.cs` | `crates/horizon-terminal/src/dropped.rs`, `TerminalWidget::drop_paths`, `drop_path`, `set_drag_hover`, `set_shell_quoting`, `set_shell_command` in `crates/horizon-ui/src/terminal_widget/features.rs` |
| `Horizon.Terminal/TerminalSmartBlocks.cs` (`TerminalSmartBlockState`), `TerminalBlocks.cs` (`CommandOf`, `OutputOf`), `TerminalView.Blocks.cs` | `TerminalDusk2Tests.cs` smart block tests | `crates/horizon-terminal/src/smart_blocks.rs` (the rules and the block type), the pane's folding, timing, header and badges in `terminal_widget/features.rs`, with `CommandBlock` now defined in `horizon-terminal` and re-exported by `terminal_widget` |
| `Horizon.Terminal/TerminalLigatures.cs` | `LigatureShaperTests.cs` (`TerminalLigatures_shape_row...`) | `crates/horizon-ui/src/terminal_widget/ligatures.rs`, used by the pane's text drawing through `Font::with_features` and `Font::layout_at_caret` |
| `Horizon.Terminal/TerminalView.Minimap.cs`, `Horizon.UI/Drawing/UIMinimap.cs` | Dusk `DuskScene.SelfTest.Scroll.cs` | `crates/horizon-terminal/src/minimap.rs` (geometry, bars, press and drag rules), the pane's layout, painting and pointer routes in `terminal_widget/features.rs` |

The pane integration touches these files, all inside the allowed set: `terminal_widget.rs` (new fields, `grid_size`, `measure`, `tick`, `press_left`, `on_pointer`, `paint_into`, `paint_row`, `flush_run`, `text_at_caret`, `set_source`), `terminal_widget/emulator.rs` (a mark serial and the trimmed row count), `overlays.rs` (marks and find highlights follow the rows of the view), `graphics.rs` (images follow the rows of the view), `transport.rs` (the quoting follows the shell a started process runs).

## Regression sources

- `crates/horizon-terminal/src/dropped.rs` tests: the C# cases of `TerminalDroppedPathsTests`, the shell and command detection, every special character, WSL drive paths, several paths in one drop, Unicode, control characters.
- `crates/horizon-terminal/src/smart_blocks.rs` tests: the C# smart block cases (fold, projection, row mapping both ways, collapsed summary, sticky header, durations and their format, actions), plus merging of folds, id stability and forgetting trimmed blocks.
- `crates/horizon-terminal/src/minimap.rs` tests: row and gap geometry, the slider, press and drag rules, the earned rule, bars per run.
- `crates/horizon-ui/tests/terminal_features.rs` (new): through a real pane and emulator. Dropped files per quoting between the bracketed paste marks and bare, no newline ever typed, a path with a control character refused, a finished pane refusing a drop, quoting following the started shell, folding and opening blocks, folds never reaching the screen rows, blocks off, timing of a watched command, actions of a failed block, the sticky header over a long output, the minimap coming up and taking columns from the cells, press and drag scrolling, the alternate screen, a too narrow pane, ligatures cut under the cursor, ligatures off, a wide character cutting a run, colour changes, the settings applied together, a font size change and a resize keeping folds, a new source forgetting folds.
- `crates/horizon-ui/src/terminal_widget/features_tests.rs` (new, compiled only for tests): the actions and clipboard that only this crate can read from an `EventCtx`: copy command, copy output, the host actions for rerun and ask the agent to fix, the fold action and a press on a header button.
- `crates/horizon-ui/tests/terminal_transport.rs` was not changed. Its existing cases still compile with the new pane.

The runtime behaviour of all of these is unverified until someone runs them. Expected values that depend on a font (the ligature columns, now with `Font::inter`) and on timing (the 2 s duration test) were worked out by hand from the code.

## Host handoff: dropped files

`horizon_input::InputEvent` has no drop variant and `horizon-input` is not part of this assignment, so nothing was added there. The engine already reports drops to a scene: `Scene::file_hovered(ctx, Option<PathBuf>)`, `Scene::file_dropped(ctx, PathBuf)` and `Scene::file_dropped_data(ctx, name, bytes)` in `src/engine.rs`, called from `src/platform.rs`. The host scene must forward them to a terminal pane. The calls it needs, all on `TerminalWidget`:

- `set_drag_hover(Some(count))` while files are held over the pane, and `set_drag_hover(None)` when they leave. The pane then draws a border and the caption "Paste N paths into <shell>".
- `drop_path(&Path) -> bool` for each dropped file, or `drop_paths(iterator of &str) -> bool` for a set. They type the quoted paths as a paste, so between the bracketed paste marks when the program asked, each path followed by a space, never a newline. They return false when nothing was typed.
- Give the pane the focus (`EventCtx::focus`) when it takes the drop. The target is the pane under the pointer, or the focused pane when the platform gives no position.
- `file_dropped_data` carries bytes, not a path, and a pane has nothing to type for it. The host should save it somewhere and then call `drop_path`, or ignore it.

Other host-facing API: `set_shell_quoting(Quoting)` and `set_shell_command(id, command)` (the quoting is also set by `spawn_process` from the started command, unless one was chosen), `apply_features(&FeatureSettings)` for the settings, and the action strings `terminal.block:<name>:<prompt_row>` with names `rerun` and `ask_agent_to_fix` (`ACTION_BLOCK_PREFIX`), which the host decides what to do with. Two default methods were added to `TerminalSource`, `marks_serial()` and `rows_trimmed()`, so another source keeps working and the blocks of a source that does not implement them stay as they were.

The layout owner confirmed that `Widget::theme_changed` is called before layout and events. The pane stores no theme (it gets it at paint, and `TerminalSplits` passes `ctx.theme` to its children the same way), so no hook was added. The explicit terminal font size is untouched, and the ligature font is re-derived when the pane's font changes.

## Intentional differences from the C#

- The C# builds `TerminalSmartBlockState` and `TerminalLigatures` and only its tests use them. The Rust wires them into the pane, so they are live. The C# minimap and the paste of dropped paths were live already.
- A dropped path with a control character (a newline, a carriage return, an escape, a tab) is not typed at all. The C# typed it. The pane never types a newline, because a path with one would run a command.
- Rerun and ask the agent to fix are not typed by the pane. They are actions to the host. The pane never starts a command, which keeps the transport opt-in as before.
- Only a block whose whole body is in the scrollback can fold. The rows of the screen are the program's, and hiding them would break the cursor, the input method and the overlays.
- Block ids are the prompt row plus the rows trimmed from the scrollback, so a fold stays on its block as old rows are dropped.
- Times are seconds of the pane's own clock, the sum of the `dt` of its ticks, not `Stopwatch` or `Instant` (they are not on wasm). A duration therefore has the granularity of a tick. A command that had already run when the pane first saw the marks has no time.
- The ligatures come from the font's own shaping through `Font::with_features` (ligatures, contextual and discretionary features) and `Font::layout_at_caret`, in place of the C# table of sequences. They are shaped per run of plain narrow cells of one look, not per row, so a colour change, a wide cell or a combining mark ends a run. The cursor's ligature is cut only on the cursor's row while the view is at the bottom.
- The minimap row cache is keyed by the row of the whole plus the rows trimmed, so it survives the scrollback limit.
- The minimap takes `WIDTH + GAP + scroll bar + 4` px from the width of the cells while it is up, and it is left out when fewer than 10 columns would remain.

## Known limits

- A copy across a folded span includes the hidden rows, on purpose (see the folds section below).
- A picture whose first row is folded away is not drawn. A picture that starts in view and reaches into a fold is cut at the fold.
- The scroll bar and the minimap count rows of the whole, not display rows, so with folds the thumb does not move in step with the rows the view shows.
- The header and the badge buttons are hit-tested from the geometry of the last layout, not through the widget tree.

## Checks run

All from `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust`, through PowerShell with `.cargo\bin` on the path.

- `rustfmt --edition 2024` on the files this assignment owns (the three new `horizon-terminal` modules, the `terminal_widget` modules, the two new test files and `terminal_widget.rs`): exit 0.
- `cargo check -p horizon-terminal -p horizon-ui --tests --message-format short` (native `x86_64-pc-windows-msvc`): finished, exit 0. The warnings are the five of `horizon-ui` lib outside this assignment (`navigation.rs`, `layout_script.rs`, `menus.rs`, `panels.rs`) and two in the lib test build (an unused `ptr_event` in `runtime.rs` and a `grid` helper in the `terminal_widget.rs` tests that was already unused).
- `cargo check -p horizon-ui --test terminal_features --test terminal_transport`: finished, exit 0.
- `cargo check -p horizon-terminal -p horizon-ui --target wasm32-unknown-unknown` (libraries): finished, exit 0.
- `cargo check -p horizon-terminal --tests --target wasm32-unknown-unknown`: finished, exit 0.
- `cargo check -p horizon-terminal -p horizon-ui --tests --target wasm32-unknown-unknown`: failed in `horizon-syntax`, which `horizon-ui` pulls in for its tests, before reaching `horizon-ui`. The errors are in another owner's work in progress (see the last section). The `horizon-ui` library alone checks for wasm, as listed above, so only the wasm check of the `horizon-ui` test sources is missing.
- Installed targets (`rustup target list --installed`): `wasm32-unknown-unknown` and `x86_64-pc-windows-msvc`. No other target is installed, so none was checked.

## Remaining blockers

- The host scene has to forward drops as described above. Until it does, the drop route exists and is tested through the pane but no window event reaches it.
- Someone has to run the new tests. They have since been run, see the last sections.
- `cargo check --tests` for `wasm32-unknown-unknown` could not complete while `crates/horizon-syntax` was broken by another change in progress (`textmate_regex` and a missing `unicode_props` module in `lib.rs`). That is outside this assignment.
- A settings page entry for the four switches (`FeatureSettings`) is not added, since the settings pages are not in the owned files. `apply_features` is the call a settings owner needs.
- The C# `TerminalLigatures` OpenType table is not ported as data, on purpose (see above). A font without ligature features draws no ligatures.

## Phase 1 runtime fixes (baseline `cargo test --workspace --all-features --no-fail-fast`, 2026-12-20)

The baseline in `target/astra-integration/native-baseline/all-failures.tsv` had 16 failures in the terminal scope: 5 in `horizon-terminal`, 7 in the `horizon-ui` library and 4 in `tests/terminal_features.rs`. All are fixed and re-run. The cause of each, and for every test that was changed the evidence for changing it:

Defects fixed in code:

- `Row::text` of `horizon-terminal` (`lib.rs`) kept the blank cells that carry a background, link or inverse, so `erase_keeps_background` read `klm       `. The C# `TerminalRow.Text` drops every trailing blank, whatever its colour (`TerminalCell.cs`, `IsBlank` is the character alone), and `Horizon.Tests/UI/TerminalScreenTests.cs` `Erasing_clears_what_it_says_and_keeps_the_background` asserts `klm`. The Rust now trims by `Cell::is_blank`, and the test is unchanged.
- A triple click never selected the line when the double click before it had selected a word: the pane compared the click with the selection anchor, which the word selection had moved to the start of the word. It now compares with the cell of the last press (`Selection::last_cell`). The C# compares with the anchor too, so a triple click in the middle of a word is broken there as well; the Rust test `a_click_selects_nothing_a_double_click_a_word_a_triple_the_line` and the intended behaviour (a triple click is the line) are the evidence. The test is unchanged.
- The view did not hold still when output was fed between ticks (`the_view_holds_still_while_output_scrolls`): the rows added before the wheel was turned were counted as added after it, at the next tick. `TerminalWidget::feed` now holds the view when the rows arrive (`hold_view`), and the tick calls the same code for rows that come through the transport. The test is unchanged.
- Selected text kept the blanks at the end of what a selection took on its last row. The C# `SelectionText` takes `row.Text(from, to)`, which drops them. `selected_text` now trims every row that is not wrapped. The test is unchanged apart from the next item.
- The time of a block was counted in the clamped step of the animations (one second at most per tick), so a long pause counted as one second. The blocks' clock now runs on the real `dt` of the tick. The test `a_command_the_pane_saw_run_has_its_time_and_one_it_found_finished_has_none` is unchanged.

Tests corrected, each with its evidence and with the coverage kept or made stronger:

- `tests::byte_at_a_time_utf8_and_partial_csi` and `tests::wide_and_combining_chars` (`horizon-terminal`), and `grid_sgr_wide_combining_and_title` (`horizon-ui`): the source of the tests had lost its non-ASCII characters (a `?` for the euro sign, the wide character and the combining mark, a precomposed `é` where the C# has `e` and a combining acute). They are written back from `TerminalScreenTests.cs` (`Half_a_sequence_waits_for_the_rest_and_utf8_is_put_together_across_feeds`, `A_wide_character_takes_two_cells_and_a_mark_combines_onto_the_one_before`) with escapes, so they cannot be lost again, and the wide test also asserts the wrap of the last wide character to the next row as the C# does.
- `tests::copy_range_selection`: the method documents its end as exclusive and the test passed `4` for "wor". It now asserts `3` for "wor", `4` for "worl", and the reversed range. Nothing calls the method, and there is no C# counterpart.
- `intellisense::tests::git_subcommands_come_first`: both `stash` and `status` are prefix matches of `sta`, and the C# `FuzzyScore` (which the Rust ports line by line, `720 + ... - candidate length`) ranks the shorter one higher, so `stash` goes first. The test now asserts that: the first is a subcommand, it is `stash`, and `status` is a subcommand that nothing longer is above.
- `selection_text_joins_wrapped_rows_and_trims_blanks`: the 4 row grid selected whole is `abcdefgh\nij\n` by the C# `SelectionText` (no newline after the last row); the test expected one more. It asserts that, and a 5 row grid for the extra empty row.
- `terminal_widget::features_tests`: my own tests were wrong, not the code. The command in the fixture had no next prompt, so it owned every later row and was not foldable; a drain of the actions was missing for the `terminal.resize` the first tick emits. The fixture now ends the command with the next prompt and drains the sizing action.
- `tests/terminal_features.rs` ligatures: the fixture font was wrong. Measured with the shipped fonts, Cascadia Mono shapes one glyph to a character for `->`, `=>`, `!==`, `www` and `ffi` (it is the variant without programming ligatures), Inter joins `->` and `=>`, Hack none. The C# test uses a synthetic table that maps those two sequences, so the pane now uses Inter, which gives the same columns the C# asserts (`8,2` and `13,2`, then only `13,2` with the cursor on column 9). A new case asserts that Cascadia Mono has no runs. The doc comments that said Cascadia Mono has `=>` and `->` ligatures were corrected (`ligatures.rs`, `features.rs`). `Font::cascadia_mono` in `horizon-graphics` says the same in its doc comment and is not in this scope: shared need, see below.

## Results of the focused reruns

Run from `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust` with `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0` (the first runs of `horizon-terminal` used the workspace target on D with `CARGO_BUILD_JOBS=2`).

- `cargo test -p horizon-terminal`: 83 passed, 0 failed (before: 5 failed).
- `cargo test -p horizon-ui --lib --test terminal_features --test terminal_transport`: library 142 passed, 0 failed (the 7 terminal failures were in it; the rest were already passing and are not in this scope); `terminal_features` 24 passed, 0 failed (before: 4 failed, 20 passed); `terminal_transport` 6 passed, 1 ignored, 0 failed. The ignored one is `native_shell_reports_last_output_and_exit`, which starts a real shell and is opted into on purpose (it was ignored before, and was not run now).
- `rustfmt --edition 2024` on the files of this scope: exit 0.
- `cargo check -p horizon-terminal -p horizon-ui --lib --target wasm32-unknown-unknown`: finished, exit 0. `cargo check -p horizon-terminal --tests --target wasm32-unknown-unknown`: finished, exit 0. The wasm check of the `horizon-ui` test sources was not repeated (it needs `horizon-syntax`, which another owner was changing).

Reproduce with:

```
$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'; $env:CARGO_PROFILE_DEV_DEBUG='0'
cargo test -p horizon-terminal
cargo test -p horizon-ui --lib --test terminal_features --test terminal_transport
```

## Shared needs

- `horizon-graphics` `Font::cascadia_mono` doc comment says the font has `calt` programming ligatures. The shipped file is Cascadia Mono, which has none (measured above). The comment, and any editor setting that relies on it, should name a font that does, or the shipped font should be Cascadia Code. Not changed here.
- The `all-features` build of `horizon-terminal` pulls in `horizon-syntax`, which did not compile for a while during this work (another owner's `hidl_lex.rs`, `E0521`); the default features were used for the terminal rerun.

## Rerun after the 14:39 SAST quiet period

Same environment as above (C: target, 3 jobs, incremental off, debug 0), 2026-12-20 after 14:41 SAST.

- `cargo test -p horizon-terminal --all-features`: 95 passed, 0 failed (the 83 of the default features plus the feature-gated ones; the `horizon-syntax` build error seen earlier is gone).
- `cargo check -p horizon-terminal -p horizon-ui --tests --target wasm32-unknown-unknown`: finished, exit 0. This closes the open item above: the wasm check of the `horizon-ui` test sources passes.
- `cargo test -p horizon-ui --test terminal_transport`: 6 passed, 1 ignored, 0 failed, after the fixture of `resize_preserves_unicode_cells_and_cursor_after_scrollback_trimming` got its wide character back (see `encoding.md`).
- Real shell opt-in, `cargo test -p horizon-ui --test terminal_transport -- --ignored native_shell_reports_last_output_and_exit`: 1 passed in 0.45 s. The test starts one `cmd.exe /D /Q /C echo horizon-terminal-end` (`/D` skips the user's AutoRun, so no user configuration is read or changed), ticks the pane for at most 10 s, checks that the process ended with 0 and that the screen has the echoed text, then closes the transport. It sends no input and starts nothing else.
