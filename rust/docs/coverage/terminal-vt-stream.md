# Terminal VT stream, queries & row generations

Scope:
- `crates/horizon-terminal/src/lib.rs` (row generation tracking, `erase_in_line` `pending_wrap` preservation, query wiring)
- `crates/horizon-terminal/src/vt_queries.rs` (pure DECRQM, DECRQSS, OSC 4/10/11/12, OSC 52 write-only parser, CPR, DSR, DA1/DA2, XTVERSION, Kitty query helpers)
- `crates/horizon-terminal/tests/reference_vt_stream.rs` (malformed UTF-8, 7-bit/C1 string terminators across arbitrary chunks)
- `crates/horizon-terminal/tests/terminal_queries.rs` (`TerminalQueriesTests` + line drawing/tabs/bell + C1 `0x9C` regression)
- `crates/horizon-terminal/tests/terminal_generations.rs` (`Pass5TerminalTests::Row_generation_increments_only_on_mutated_rows` + alternate screen, scroll region, erase/`pending_wrap`, wide orphan resize)

## Source references

- `Horizon.Tests/UI/Pass5TerminalTests.cs` (`Row_generation_increments_only_on_mutated_rows`, `VtParser_rejects_overlong_surrogate_and_out_of_range_utf8_and_reprocesses_interrupting_bytes`, `VtParser_handles_7bit_and_C1_string_terminators_across_chunks_for_OSC_DCS_and_SOS_PM_APC`)
- `Horizon.Tests/UI/TerminalScreenTests.cs` (screen grid, scroll region, alternate screen, line drawing/tabs/bell, modes/queries, resize reflow)
- `Horizon.Tests/UI/TerminalQueriesTests.cs` (DECRQM private & ANSI, mode 2026, OSC 4/10/11/12 palette colors, DECRQSS `" q"`/`"m"`/`"r"`/unknown, OSC 52 write-only safety)

## Production changes

- `Row::generation(&self) -> u64` and `Row::touch(&mut self)`: private `u64` counter incremented directly at mutation sites (`clear`, non-empty `fill`, `DECALN`, `print_char`, combining/cluster join/widen, `clear_wide_at`, `break_wide_at`, `erase_range`, `erase_in_line` wrap clear, `erase_in_display`, `insert_cells`, `delete_cells`, alt-screen `resize` when width changes or trailing wide cell is cleared). No per-character screen scan.
- `Row` implements `PartialEq`/`Eq` over `cells` and `wrapped` only so content equality is independent of mutation count.
- `erase_in_line` now leaves `pending_wrap` intact, matching C# `TerminalScreen.EraseInLine` (ConPTY relies on `pending_wrap` surviving `EL`). `erase_in_display` continues to clear `pending_wrap`.
- `vt_queries::osc_color_query_reply` uses `strip_suffix(";?")` for OSC 4 so malformed extra segments (e.g. `4;1;junk;?`) are rejected.
- `vt_queries::parse_osc52_write` rejects `"?"` (including trimmed `" ? "`), `compact_len % 4 == 1`, missing `;`, invalid base64, and invalid UTF-8; read requests never emit events or replies.
- `vt_queries::decrqss_reply` matches C# `TerminalScreen.Dcs` (`" q"` with 0->1, `"m"` -> `"0m"`, `"r"` -> 1-based margins, unknown -> `\x1bP0$r\x1b\\`).

## Known notes / limits

- Rust `Terminal` has no public raw `IVtHandler` callback API; VT stream tests assert observable screen/title/event/response state.
- DCS C1/7-bit stream test uses generic DCS (`ESC P ! p ... ST`) because no-intermediate `q` maps to Sixel.
- `ScreenEvent` was not modified (widget owner confirmed `BlockTracker::sync` handles blank rows).
