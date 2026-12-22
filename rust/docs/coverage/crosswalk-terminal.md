# Terminal parity crosswalk (Phase 1)

Scope (read-only inventory): C# `Horizon.Tests/UI/Pass5TerminalTests.cs`, `TerminalHostTests.cs`, `TerminalScreenTests.cs`, `TerminalLineEditorTests.cs`, `TerminalLinksAndProblemsTests.cs` vs Rust `crates/horizon-terminal` (including inline `#[cfg(test)]` in `src/*.rs`) and `crates/horizon-ui/tests/terminal_features.rs`, `terminal_transport.rs`.

Artifacts: [terminal.csv](crosswalk/terminal.csv)

## Totals (generated from CSV rows)
- CSV rows: **74**
- C# `[Fact]/[Theory]` test methods (one row each): **73** (Pass5=18, TerminalHost=17, TerminalScreen=14, TerminalLineEditor=12, TerminalLinksAndProblems=12)
- Non-test helper rows: **1** (`AssertNoOrphanedWideCells`)
- Dispositions (all rows): **ported=27**, **partial=13**, **missing=33**, **n/a-helper=1**
- Dispositions (test methods only): **ported=27**, **partial=13**, **missing=33**

## Notes
- Checked Rust inline `#[cfg(test)]` (not only `tests/`): `horizon-terminal/src/lib.rs` contains screen/parser/key/graphics tests (e.g. `text_wraps_and_tracks_cursor`, `resize_reflows_wrapped_lines`, `byte_at_a_time_utf8_and_partial_csi`, `modes_and_responses`, `input_encoding_keys_and_paste`) plus `graphics.rs`/`program.rs`/`split_tree.rs`/`smart_blocks.rs` tests.
- Strong direct parity: `TerminalLinksAndProblemsTests` -> `crates/horizon-terminal/tests/problem_matchers.rs` (all 12 test methods ported). Session/profile core also has direct parity in `profile_sessions.rs` for selected host/session cases.
- "Ported/partial" is semantic mapping from source/read assertions; no runtime execution in this turn. No builds/Cargo/apps run.

## High-impact missing/partial cases
1. **Pass5 wide-char orphan matrix + alt-screen resize cursor restore + row-generation invalidation**: missing.
2. **VT UTF-8 invalid-sequence rejection/reprocessing and full 7-bit/C1 OSC/DCS/SOS/PM/APC chunked terminator matrix**: partial.
3. **TerminalKeys Kitty non-BMP/lone-surrogate and X10 mouse clamp/overflow matrix**: partial.
4. **TerminalHost command/key/settings/OSC7/file-detect/hooks semantics**: mostly missing.
5. **TerminalLineEditor/HIDL REPL UI behavior**: mostly missing (some REPL code exists, no named parity tests).
6. **Session unchanged-comparison allocation guarantee**: missing (no perf measurement).
