# Scripting in Horizon 2D Rust (`horizon-hidl` v1)

Status date: 2026-12-20. Companion to [`hidl-compat.md`](hidl-compat.md).

## Inventory correction: `horizon-scripting` / `nethost` do not exist in `horizon/rust`

[`opt-in-inventory.md`](opt-in-inventory.md) line 57 currently states:

> `horizon-scripting` C# binding checks are feature/target/toolchain gated (NETSDK/`dotnet`/nethost/native AOT prerequisites) and not represented as the same harness ignore count; follow `scripting.md`.

Verified against the live checkout (`horizon/rust`):

- **No `horizon-scripting` crate exists.** The 22 workspace crates under `horizon/rust/crates/` are: `horizon-atlas`, `horizon-audio`, `horizon-bridge`, `horizon-camera`, `horizon-content`, `horizon-core`, `horizon-docking`, `horizon-graphics`, `horizon-hidl`, `horizon-input`, `horizon-layout`, `horizon-lighting`, `horizon-particles`, `horizon-physics2d`, `horizon-scene`, `horizon-syntax`, `horizon-terminal`, `horizon-text`, `horizon-tilemap`, `horizon-tooling`, `horizon-tween`, and `horizon-ui`.
- **No `nethost` or NativeAOT binding workflow exists** in `horizon/rust/Cargo.toml`, any `crates/*/Cargo.toml`, or `horizon/rust/src/`.
- **No C# reflection bridge (`HidlInterop` / `dotnet.*`) exists** in Rust (and none is planned for 2D Rust: no reflection and no arbitrary native execution).
- **Recommended correction for the `opt-in-inventory.md` owner**: replace line 57 with a note that 2D Rust scripting uses the zero-dependency pure-Rust `horizon-hidl` v1 crate (no `nethost`, no NativeAOT, no `#[ignore]` runtime tests; native + `wasm32-unknown-unknown` clean), and that `HidlInterop` (`dotnet.*` reflection) is intentionally omitted.

The separate `hidl/` repository is unrelated to this crate and is not touched by Horizon 2D v1 compatibility work.

## Runtime architecture and confirmed v1 consumers

`crates/horizon-hidl` has zero dependencies, enforces `unsafe_code = "forbid"` via workspace lints, builds for `wasm32-unknown-unknown`, and exposes no reflection or native code execution.

Confirmed v1 consumers in `horizon/rust/crates/`:

| Crate | Modules using `horizon_hidl` | Role |
|---|---|---|
| `horizon-atlas` | `src/definition.rs`, `src/grid_sheet.rs` | Atlas and grid-sheet `.hor` definitions |
| `horizon-content` | `src/localization.rs`, `src/scripts.rs` | Localization data and script/asset loading |
| `horizon-terminal` | `src/hidl/{plugin,repl}.rs`, `src/tui/{keys,screen}.rs`, `src/commands.rs`, `src/sessions.rs`, `src/settings.rs`, `src/tui.rs` | Terminal plugins, REPL, TUI programs, and settings |
| `horizon-ui` | `src/layout_script.rs`, `src/layout_script/{kinds,scripted}.rs`, `src/settings/{draw,input,menus,model,page,source,terminal_features}.rs`, `src/skin/{metrics,renderer,surfaces}.rs`, `src/terminal_widget/plugin_host.rs`, `src/editor.rs`, `src/file_browser.rs` | Scripted layouts, skins/themes, settings, and editor/browser integration |

Note: `horizon-hidl`'s `tests/real_files.rs::every_hor_file_of_the_repository_parses` parses every real `.hor` file in the repository with zero user directories.

## Key gaps closed and remaining parity boundaries

Closed in the 2026-12-20 owner13 pass (details and logs in [`hidl-compat.md`](hidl-compat.md)):

- `write_styled` now filters `Value::Function(_)` before empty-list and short-list formatting (`src/document.rs`, `tests/serializer.rs::write_styled_omits_functions_in_short_lists`).
- `writer::format_number` now preserves `-0.0` as `"-0"` (`src/writer.rs`), caught by strengthening `tests/data.rs::native_values_round_trip_and_parse_with_the_language` to match C# `HidlDataTests.cs` line 47.
- `crosswalk-review.md` pair #8 (`HidlPreprocessorTests.Only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were`) is now closed with direct 12-line blanking checks, CRLF/nested/`#undef`/inline-`#` checks (`src/preprocess.rs`), and runtime absence/indented-directive checks (`tests/source.rs`).
- Added `crates/horizon-hidl/tests/serializer.rs` covering all 5 tests of `Horizon.Tests/Scripting/HIDLSerializerTests.cs`.

Remaining intentional differences and gaps:

- **`HidlInteropTests` (`dotnet.*` reflection)**: intentionally not ported; Rust hosts expose members explicitly through `HostObject`, `HostValue`, and `define_*` callbacks.
- **`HIDLSerializer` reflection attributes**: replaced by declarative macros (`hidl_data!`, `hidl_enum!`); unlisted fields are omitted rather than discovered via reflection.
- **Numbers**: `f64` internally (`float` in C#); `read_data` still enforces C# `float` finite/underflow bounds, while `from_json`/`to_json` preserve exact decimal digits via `json.rs`.
- **Single-quoted strings**: accepted in scripts, refused in `read_data`/`to_json` with the C# double-quote rule.
- **Offsets**: `lex_lenient` token `index`/`length` are bytes (UTF-16 units in C#); LSP callers convert from `line`/`column`.
- **Syntax colouring**: lives in `horizon-syntax` (not `horizon-hidl`), consuming `lex_lenient`.
- **Host file I/O**: `HIDLRuntime.GenerateValue`, `Save`, and `RunFile` are delegated to the host (e.g. `run_with_resolver`).
- **Missing C# binding workflow**: none required for pure-Rust 2D v1 scripting; if a future project wants embedded .NET scripting it would be a separate opt-in native host crate outside `horizon-hidl` and outside the 2D Wasm-compatible runtime.

## Verification summary (2026-12-20, owner13)

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`.

- `cargo test --locked -p horizon-hidl`: **exit 0 — 169 passed, 0 failed, 0 ignored** (lib 3, `data` 6, `host_objects` 9, `host_values` 6, `json` 22, `language` 42, `lenient` 10, `library` 15, `live_hosts` 7, `real_files` 1, `serializer` 6, `shorthand` 17, `source` 21, doc-tests 4). Log: `manual-next/owner13/horizon-hidl-native-tests.log`.
- `cargo check --locked -p horizon-hidl --lib --tests --target wasm32-unknown-unknown`: **exit 0 — 0 warnings**. Log: `manual-next/owner13/horizon-hidl-wasm-check.log`.
- `rustfmt --check --edition 2024 --config skip_children=true ...` (touched files): **exit 0**. Log: `manual-next/owner13/horizon-hidl-rustfmt-check.log`.
- Mapping CSV: `manual-next/owner13.csv`.
