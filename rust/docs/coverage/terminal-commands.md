# Terminal commands & shortcuts coverage (Horizon Rust)

Source of truth:
- `Horizon.Terminal/Hosting/TerminalCommands.cs`
- `Horizon.Terminal/Hosting/TerminalShortcut.cs`
- `Horizon.Tests/UI/TerminalHostTests.cs` (command and shortcut cases)

Rust implementation:
- `crates/horizon-terminal/src/commands.rs` (`ShortcutKey`, `KeyPress`, `Shortcut`, `CommandOwner`, `TerminalCommand`, `TerminalCommands`, `KeysError`)
- Integration tests: `crates/horizon-terminal/tests/terminal_commands.rs`

## Verified contract mapping

| C# method / behavior | Rust test(s) | Notes |
|---|---|---|
| `A_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered` | `keys_files::a_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered` | Covers pre-load, late registration, case-insensitive lookup, and empty-string unbinding (`hidl` feature). |
| `A_later_keys_file_goes_over_an_earlier_one` | `keys_files::a_later_keys_file_goes_over_an_earlier_one_and_a_missing_one_is_skipped`, `keys_files::keys_files_on_disk_are_read_in_the_order_named_and_a_missing_or_unreadable_one_is_said_or_skipped` | Layer precedence and missing/unreadable skip behavior. |
| `A_press_finds_its_command_and_an_owner_takes_its_commands_away` | `a_press_finds_its_command_and_an_owner_takes_its_commands_away` | Exact modifier matching, execution, `unregister(owner)`. |
| `A_keys_file_is_written_so_that_it_reads_back` | `keys_files::a_keys_file_is_written_so_that_it_reads_back`, `keys_files::every_command_exports_and_reads_back_to_where_it_is` | HIDL write/read round-trip, quoting, deterministic order, `#define dusk` compatibility. |
| `A_plus_can_be_the_key` | `a_plus_can_be_the_key`, `a_press_made_of_terminal_input_finds_the_command_the_plus_text_names` | `Ctrl+Shift++` -> `Ctrl+Shift+=`, `Ctrl++` -> `Ctrl+=`, `++` -> `=`, bare `+` rejected. |

## Intentional differences

- Keys a terminal never receives (keypad, caps lock, media keys) are excluded from `ShortcutKey`.
- `primary_is_command` is stored on `TerminalCommands` instead of read from a global static so both macOS and PC rules are testable everywhere.
- Problem reports are both passed to `on_problem` and queued for `take_problems`.
- `on_changed` only fires when a change actually occurred (`unregister` with no matching commands is a no-op).
- Non-`hidl` builds keep the full registry and shortcut API; file read/write returns `KeysError`.
