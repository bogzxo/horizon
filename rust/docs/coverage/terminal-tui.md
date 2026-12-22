# Terminal TUI programs (C# -> Rust)

Compared `Horizon.Terminal/Hosting/TerminalTui.cs`, `TerminalTuiKeys.cs`, `Horizon.Terminal/Assets/terminal/tui/{git,processes}.hor`,
and `Horizon.Tests/UI/TerminalTuiTests.cs` with `crates/horizon-terminal/src/tui.rs` (private parts in `src/tui/{host,keys,screen}.rs`),
narrowly adapted Rust-shipped assets in `crates/horizon-terminal/assets/tui/{git,processes}.hor`,
`crates/horizon-terminal/tests/terminal_tui.rs`, and `crates/horizon-terminal/tests/terminal_tui_host.rs`.
Original C# source and assets were **not** modified.

## What is in Rust

- `tui::TerminalTui` is a `TerminalProgram`: bytes in, bytes out for the pane's emulator. Takes the alternate screen
  and hides the cursor on `attach`, draws every frame whole and synchronised (`?2026`), and restores the screen/cursor
  on exit with code through `ProgramOutput::exit`.
- `tui::parse_keys` reads terminal bytes back into `{ name, text, ctrl, alt, shift }`.
- `TuiProcess` uses explicit `memory: Option<f32>` and `threads: Option<u32>` (marshalled as `Value::Null` when `None` —
  no fabricated `0.0 MB` or synthetic `1` thread).
- **Porcelain v1 decoder (`tui::parse_porcelain_status`, `PorcelainStatus`, `PorcelainChange`)** in `src/tui/host.rs`,
  exposed to scripts as pure helper `tui.git_changes(status_output)` in `src/tui.rs` (no breaking change to `TuiHost`):
  - Decodes Git C-quoted tokens (`"..."`): `\\`, `\"`, `\a`, `\b`, `\f`, `\n`, `\r`, `\t`, `\v`, and multi-byte octal
    UTF-8 escapes (`\303\251` -> `é`).
  - Strips outer quotes only when Git C-quoted the token; preserves literal quotes inside filenames (`a"b.txt` and
    unquoted `foo"bar.txt`).
  - Splits `old -> new` only on rename/copy entries (`R`/`C`), handling quoted/unquoted sides while keeping literal
    ` -> ` inside non-rename filenames intact.
  - Leaves malformed/unterminated quoted tokens unmodified rather than panicking or dropping quotes.
- **Narrowly adapted Rust-shipped assets** (all other assets `widgets.hor`, `files.hor`, `repl.hor`, `settings.hor`
  remain included straight from `Horizon.Terminal/Assets/terminal/tui/`):
  - `crates/horizon-terminal/assets/tui/git.hor` (adapted from `Horizon.Terminal/Assets/terminal/tui/git.hor`): uses
    `tui.git_changes(status.output)` and renders renames as `{from} -> {path}` while passing raw literal paths to
    `git add --` and `git restore --staged --`.
  - `crates/horizon-terminal/assets/tui/processes.hor` (adapted from `Horizon.Terminal/Assets/terminal/tui/processes.hor`):
    sorts `null` memory below measured rows (`process.memory == null ? 1 : 0 - process.memory`) and displays `unknown`
    for `null` `memory` and `threads` (zero fabricated metrics, zero crashes).
- **Reusable production local host adapter (`tui::LocalTuiHost`, `tui::GitHostConfig`, `tui::self_process_entry`)** in
  `crates/horizon-terminal/src/tui/host.rs`, deny-by-default with explicit opt-ins:
  - `with_files(true)`: canonical root confinement (excludes escaping symlinks/junctions), 5,000-entry cap, dotfiles +
    Windows `FILE_ATTRIBUTE_HIDDEN`, strips `\\?\` display prefix on Windows, UTC `YYYY-MM-DD HH:MM`.
  - `with_git(GitHostConfig)`: direct exec (no shell), scrubs 17 inherited `GIT_*` env vars, disables hooks/system/global
    config/fsmonitor/pager/diff.external/sshCommand/editor/gpgsign/gc.auto/protocols, optional `scratch_home` isolation,
    bounded stdout/stderr pipes, timeout, strict subcommand allowlist (`status`/`log`/`show`), separate `with_stage(true)`
    opt-in for `add -- <rel_path>` and `restore --staged -- <rel_path>`.
  - `with_self_process_only(true)`: real own `pid` + exe stem with `memory: None, threads: None`.
  - `with_processes(lister)`: caller-supplied snapshot callback; `kill()` always returns `false`.
  - Portable `wasm32` stubs return empty/unavailable.

## Settings contract (for `o21`)

- Unchanged: `TuiHost::settings`, `TuiSettingsForm`, `TuiField`, `TuiHost::set_setting`.

## Tests

### `tests/terminal_tui.rs` (14 passed, `--features hidl`)
In-memory host fixtures feeding a real `Terminal`.

### `tests/terminal_tui_host.rs` (9 passed, `--features hidl`, native OS tests gated off `wasm32`)

| C# test | Rust test | Strength | Notes |
| --- | --- | --- | --- |
| `The_file_picker_narrows_goes_into_folders_and_hands_a_path_to_the_shell` | `native_host::files_shipped_tui_handles_nested_dirs_dotfiles_spaces_unicode_and_dashes` | exact | Real scratch dir with nested folder, dotfile, spaces (quoted on Tab), Unicode (`café.txt`), leading dash (`-dash.txt`), Alt+H, `on_open`, `on_type`. |
| (security / denial) | `default_local_host_denies_all_capabilities` | n/a | Verifies default-deny through both Rust API and `TerminalTui`. |
| (security / porcelain) | `parse_porcelain_status_decodes_quotes_escapes_unicode_tabs_dashes_and_renames` | n/a | Portable unit/integration matrix: spaces, `\"`, `\\`, `\t`, octal UTF-8 `\303\251`, raw UTF-8, unquoted quotes, leading/mixed dashes, ` -> ` in non-rename name, renames/copies, unterminated quote. |
| (security / path isolation) | `native_host::files_host_blocks_traversal_and_escaping_symlinks` | n/a | Blocks `..`, sibling dir, absolute outside path, NUL (`symlink_dir` returned OS error 1314). |
| `The_git_viewer_shows_the_branch_the_changes_and_the_log` | `native_host::git_shipped_tui_covers_status_stage_unstage_special_names_log_and_show` | exact | One disposable initial local commit (`Test <test@invalid>`, no signing, empty hooks/template, `GIT_*` scrubbed) in `CARGO_TARGET_TMPDIR`. Exercises status/branch, read-only refusal of `s`, Log tab + `git show --stat` (`initial fixture`, `seed.txt`), **adapted `git.hor` `s`/`u` staging & unstaging on `-dash.txt`, `café.txt`, AND `"my notes.txt"` (unquoted display, real index update, `on_open`)**, plus real `git mv` rename (`seed.txt -> renamed seed.txt`). |
| `A_folder_that_is_no_repository_says_so` | `native_host::git_shipped_tui_reports_non_repository_folder` | exact | Real `git.exe` on non-repo scratch folder (180-col pane verifying unclipped message + `"r again"`). |
| (security / allowlist) | `native_host::git_host_rejects_untrusted_commands_flags_and_escapes` | n/a | 18 negative cases (`cmd`, `sh`, `config`, `commit`, `push`, `checkout`, `clone`, extra flags, `-n 0/301/-1`, `--output=evil`, `HEAD`, `abc;id`, escaping paths, `--worktree`, outside `cwd`). |
| (no fabricated metrics) | `native_host::self_process_entry_leaves_unmeasured_metrics_missing` | n/a | Verifies real `pid` + exe stem with `memory: None`, `threads: None` (`null` in HIDL). |
| `The_process_list_lists_this_process_and_narrows_by_name` | `native_host::processes_shipped_tui_renders_unmeasured_self_and_mixed_snapshots_and_refuses_kill` | partial | Exercises **adapted `processes.hor`** with (1) `with_self_process_only(true)` (`unknown`/`unknown`, no `0 MB`, no crash, `1 of 1`) and (2) mixed caller-supplied snapshot (`42 MB`/`7` sorted above `unknown`/`unknown`, `2 of 2`, filter `1 of 2` / `0 of 2`, `kill` refused). |

## Remaining gaps and intentional differences

- **Original C# assets unchanged**: `Horizon.Terminal/Assets/terminal/tui/{git,processes}.hor` still carry the original porcelain-quoting and null-metric issues if run under C#; the fixes live in `crates/horizon-terminal/assets/tui/{git,processes}.hor`.
- **Symlink / junction escape live test on Windows**: direct traversal (`..`, sibling dir, absolute outside path, NUL) passed; `symlink_dir` returned OS error 1314 (`A required privilege is not held by the client`), and directory junction creation was not attempted without shell/`unsafe` Win32.
- **Process enumeration**: no OS-wide process list or `kill` in `LocalTuiHost`.
- **Modified timestamp timezone**: UTC `YYYY-MM-DD HH:MM` (C# uses local time).
- **Out-of-scope**: `SettingsSource` adapter test remains with `horizon-ui` / `o21`; unchanged-session allocation parity remains a follow-up.

## Verification logs

- Saved under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\tuiAssets\` and `tuiAssets.csv`.
