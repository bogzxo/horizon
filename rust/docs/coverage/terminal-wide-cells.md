# Terminal wide-cell coverage (reference)

Scope (owned): `crates/horizon-terminal/tests/reference_wide_cells.rs` (no production edits).

## Compared (C#)
- `Horizon.Tests/UI/TerminalScreenTests.cs`: wide char takes 2 cells + combining mark; resize reflow/wrap + cursor kept on line.
- `Horizon.Tests/UI/Pass5TerminalTests.cs`: no orphaned wide/continuation halves after EL/ECH/ED/ICH/DCH/overwrite/insert-mode; resize shrink preserves/clamps cursor row; alt-screen resize clamps alt cursor and preserves saved main cursor.

## Rust assertions added (public API)
- Orphan-half invariant sweep (`is_wide`/`is_continuation`) over grid+scrollback after: EL0/EL1 on wide/continuation boundary, ECH split, ICH at continuation (right-edge drop), DCH across wide boundaries, overwrite at continuation/right-edge wrap, insert-mode at continuation half, ED0/ED1 boundaries.
- Resize shrink: keeps cursor row when content below exists; clamps cursor when cursor scrolls above grid; width reflow preserves wide chars (no orphans) and content survives shrink/grow.
- Alt screen: resize clamps alt cursor + no orphans, leaving alt restores saved main cursor/content; 1049h/1049l round-trip preserves main scrollback, text, cursor, SGR attrs and clears alt.

## Checks
- `cargo test -p horizon-terminal --test reference_wide_cells --locked` (native, shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, jobs=3, incremental=0): PASS (10 passed).
- `cargo check -p horizon-terminal --tests --target wasm32-unknown-unknown --locked` (same target/env): PASS.

## Gaps/defects
- No production defects found by these cases. Not covered here: parser/string-chunking, DECALN, scroll-region wide-char edge cases beyond existing lib tests, selection/copy over wide chars, grapheme-cluster width policy beyond current `char_width`.
