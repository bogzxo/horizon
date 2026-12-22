# Terminal settings coverage (Horizon Rust)

Source of truth:
- `Horizon.Terminal/Hosting/TerminalSettings.cs`
- `Horizon.Tests/UI/TerminalHostTests.cs` (settings cases)

Rust implementation:
- `crates/horizon-terminal/src/settings.rs` (`Platform`, `SettingKind`, `TerminalSettingInfo`, `KEYS`, `NameSet`, `TerminalSettings`, `shown_shortcut`, `zoom_help`, `described`, plus `hidl`-gated `read_settings_text`, `section_of`, `own_help`, `read`, `read_text`, `reload`, `get`, `set`, `own_entries`, `own_text`, `write_file`)
- Integration tests: `crates/horizon-terminal/tests/terminal_settings.rs`

## Verified contract mapping

| C# method / behavior | Rust test(s) | Notes |
|---|---|---|
| `A_matching_terminal_uses_the_default_or_live_editor_palette_and_saves_the_choice` | `matching_theme_resolves_live_palette_and_tracks_changes`, `hidl_settings::a_matching_terminal_saves_and_reloads_match_choice` | Pure `theme(matched)` resolution, `matched_palette_changed`, `theme_choices`, and `.hor` persistence of `"match"`. |
| `Settings_keep_what_they_dont_know_and_write_it_back` | `hidl_settings::settings_keep_unknown_keys_and_write_them_back` | Unknown keys kept in `extra`, written back with `#define dusk`, round-tripped from real scratch `.hor` file. |
| `Every_setting_is_described_and_every_description_is_a_setting` | `every_setting_key_matches_its_description_and_has_help`, `hidl_settings::every_setting_is_described_and_written_per_platform` | All 28 keys match `KEYS`, non-empty help, platform write omission for `wsl`. |
| `Non_windows_settings_omit_wsl_on_write_while_preserving_deserialization_and_mac_zoom_shortcuts` | `defaults_and_platform_zoom_help_match_csharp`, `hidl_settings::every_setting_is_described_and_written_per_platform` | Non-Windows omits `wsl` on write, deserializes `wsl: true/false` without putting it in `extra`, macOS zoom help uses `⇧⌘=` / `⇧⌘-`. |
| `A_settings_file_reread_takes_the_change_and_keeps_the_rest` | `hidl_settings::partial_reread_takes_change_keeps_rest_and_rejects_broken_file` | Missing file returns `Ok` leaving defaults, partial reread keeps unmodified fields, sectioned files preserve `editor`, invalid bell ignored, broken HIDL returns `Err` keeping prior state, numbers clamped. |

## Intentional differences

- Pure API with no disk/env/static globals: `Platform`, `matched` palette, and theme list are passed as arguments; `reload` accepts a file-reader closure.
- `NameSet` compares ASCII case-insensitively instead of full Unicode `OrdinalIgnoreCase`.
- Function values in unknown keys are not retained because they cannot be serialized back to HIDL.
- Non-`hidl` builds retain schema, defaults, `NameSet`, theme matching, and shortcut/zoom help formatting.
