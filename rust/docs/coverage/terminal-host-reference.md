# TerminalHostTests host-contract reference (Horizon Rust)

Source of truth: `Horizon.Tests/UI/TerminalHostTests.cs` (17 `[Fact]`/`[Theory]` methods).

Crosswalk source: `docs/coverage/crosswalk/terminal.csv` and `docs/coverage/crosswalk-terminal.md`.
Detailed module docs: [terminal-commands.md](terminal-commands.md), [terminal-settings.md](terminal-settings.md).

## Test-method mapping (17)

| C# test | Disposition | Rust counterpart / reference | Notes |
|---|---|---|---|
| `A_matching_terminal_uses_the_default_or_live_editor_palette_and_saves_the_choice` | ported | `crates/horizon-terminal/tests/terminal_settings.rs::matching_theme_resolves_live_palette_and_tracks_changes`, `hidl_settings::a_matching_terminal_saves_and_reloads_match_choice` | Pure `theme(matched)` resolution, change detection, `theme_choices`, and `.hor` save/reload (`hidl` feature). |
| `A_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered` | ported | `crates/horizon-terminal/tests/terminal_commands.rs::keys_files::a_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered` | Pre-load override, late registration, empty-string unbind (`hidl` feature). |
| `A_later_keys_file_goes_over_an_earlier_one` | ported | `crates/horizon-terminal/tests/terminal_commands.rs::keys_files::a_later_keys_file_goes_over_an_earlier_one_and_a_missing_one_is_skipped`, `keys_files_on_disk_are_read_in_the_order_named_and_a_missing_or_unreadable_one_is_said_or_skipped` | Layer precedence and missing/unreadable skip behavior (`hidl` feature). |
| `A_press_finds_its_command_and_an_owner_takes_its_commands_away` | ported | `crates/horizon-terminal/tests/terminal_commands.rs::a_press_finds_its_command_and_an_owner_takes_its_commands_away` | Modifier matching, execution, owner `unregister`. |
| `A_keys_file_is_written_so_that_it_reads_back` | ported | `crates/horizon-terminal/tests/terminal_commands.rs::keys_files::a_keys_file_is_written_so_that_it_reads_back`, `every_command_exports_and_reads_back_to_where_it_is` | Round-trip HIDL write/read (`hidl` feature). |
| `A_plus_can_be_the_key` | ported | `crates/horizon-terminal/tests/terminal_commands.rs::a_plus_can_be_the_key`, `a_press_made_of_terminal_input_finds_the_command_the_plus_text_names` | `Ctrl+Shift++` -> `Ctrl+Shift+=`, `PgUp` listed in `key_names()`. |
| `Settings_keep_what_they_dont_know_and_write_it_back` | ported | `crates/horizon-terminal/tests/terminal_settings.rs::hidl_settings::settings_keep_unknown_keys_and_write_them_back` | Unknown keys preserved in `extra`, `#define dusk` written, round-trip on scratch `.hor` (`hidl` feature). |
| `Every_setting_is_described_and_every_description_is_a_setting` | ported | `crates/horizon-terminal/tests/terminal_settings.rs::every_setting_key_matches_its_description_and_has_help`, `hidl_settings::every_setting_is_described_and_written_per_platform` | All 28 keys match `KEYS`, non-empty help, platform write omission. |
| `Non_windows_settings_omit_wsl_on_write_while_preserving_deserialization_and_mac_zoom_shortcuts` | ported | `crates/horizon-terminal/tests/terminal_settings.rs::defaults_and_platform_zoom_help_match_csharp`, `hidl_settings::every_setting_is_described_and_written_per_platform` | Omits `wsl` off Windows, reads `wsl: true/false` without putting in `extra`, macOS zoom glyphs. |
| `A_settings_file_reread_takes_the_change_and_keeps_the_rest` | ported | `crates/horizon-terminal/tests/terminal_settings.rs::hidl_settings::partial_reread_takes_change_keeps_rest_and_rejects_broken_file` | Missing file `Ok`, partial reread preserves fields, sectioned files preserve `editor`, broken file `Err` keeps state. |
| `A_shell_says_its_folder_with_osc_7` | ported | `crates/horizon-terminal/tests/host_contract_reference.rs::a_shell_says_its_folder_with_osc_7` | `horizon_terminal::folder_of`. |
| `The_screen_keeps_the_folder_osc_7_said` | ported | `crates/horizon-terminal/tests/host_contract_reference.rs::the_screen_keeps_the_folder_osc_7_said` | `Terminal::{feed_str, working_directory}`. |
| `A_terminal_file_is_known_by_its_folder_or_its_define` | ported | `crates/horizon-terminal/tests/host_contract_reference.rs::a_terminal_file_is_known_by_its_folder_or_its_define` (plus 17 pure/disk `terminal_files` tests) | `horizon_terminal::terminal_files` folder prefix, platform path rules, BOM head read, `#define dusk`, `user_folder_plan`. |
| `A_sessions_file_reads_back_as_the_object_it_declares` | ported (existing) | `crates/horizon-terminal/tests/profile_sessions.rs::a_sessions_file_reads_back_as_the_object_it_declares` | Existing session test, not duplicated. |
| `Session_snapshot_matches_every_persisted_tab_and_pane_field` | ported (existing) | `crates/horizon-terminal/tests/profile_sessions.rs::a_snapshot_matches_every_persisted_tab_and_pane_field` | Existing session test, not duplicated. |
| `An_unchanged_session_comparison_allocates_nothing` | missing | (none) | Allocation-counter perf assertion not ported in this scope. |
| `Every_hook_and_every_core_function_is_described` | out-of-scope | (none) | Plugin hook/core API lives under `hidl/` (owned by another owner). |

## Totals (17 rows)

- Ported: **15** (13 in owned suites + 2 existing mapped session tests)
- Missing / out-of-scope: **2** (`An_unchanged_session_comparison_allocates_nothing`, `Every_hook_and_every_core_function_is_described`)

## Companion suites

- `crates/horizon-terminal/tests/terminal_history.rs`: 15 tests covering `TerminalHistoryTests` over the existing `features::TerminalHistory` and `HistoryCursor` (no duplicate type), plus `HistoryStore` deferred/eager/batch/error paths and `load_reader`/`write_to`/`split_lines`/`lines_of`.

## Notes

- No new `ScreenEvent` variant added (`BlockTracker::sync` confirmed by widget owner for blank rows; exact `Erased` contract proposal documented separately in the report if needed later).
- Logs saved under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\terminalHost\`.
