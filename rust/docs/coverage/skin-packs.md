# Skin Packs (`UISkinPackTests`) Coverage

Comparison of C# `Horizon.Tests/UI/UISkinPackTests.cs` (19 tests), `Horizon.UI/Skinning/{UISkin.Loading.cs, UITheme.cs, UIPalette.cs, UIPalette.Terminal.cs}`, and `Horizon/Rendering/2D/Spriting/SpriteSheetDefinition.cs` against the Rust implementation in `crates/horizon-ui/src/skin.rs`, `crates/horizon-ui/src/skin/{palette.rs, metrics.rs, renderer.rs, applier.rs}`, and `crates/horizon-atlas/src/definition.rs`.

## Production Fixes Applied

1. **`crates/horizon-atlas/src/definition.rs`**
   - Reject `themes: "layers"` on an Aseprite file with zero top-level layers (`has themes on layers and '...' has no layers`), matching C# `SpriteSheetDefinition.cs:367-368`.
   - Record layer indices (`idx as i32`) when populating `themes` from Aseprite layers.
   - Reject present non-number values for `inherit.scale`, `image.scale`, `sprite.w`, `sprite.h` (even when `image.size` provides a default), `sprite.block`, `sprite.scale`, and `sprite.time`, and present non-string `image.fallback`, matching C# `Number(...)` / `StringValue` checks.
   - No false format bans added: out-of-bounds sprite rectangles, oversized/negative nine-slice borders, and extra metadata (`template`, `alias`, `trimmed`, `rotated`, `mirror`, `tile`) remain accepted by the loader.

2. **`crates/horizon-ui/src/skin.rs`**
   - Added `SkinPack::validate_theme_bases()` invoked in `SkinPack::load_themed` after `load_with_inheritance` so missing `base` references on unselected themes (e.g. `themes/lost.hor`) fail on default load with `"hasn't got"`, matching C# `UISkin.Loading.cs:107-111`.
   - Added `pub(crate) fn art_theme(&self) -> Option<&str>` so the renderer resolves a theme's explicit `art` layer/theme override (without inheriting `art` from `base`), matching C# `UITheme.Art`.
   - Filtered `"art"` out of applied theme entries in `SkinPack::select_theme` so it does not leak into `tokens.metric_types`.
   - Rejected non-object `themes` (`"themes has to be an object, a theme under every name."`), non-object `regions` (`"regions has to be an object."`), and non-string `title`, `art`, or `base` inside themes (`check_theme`).
   - Fixed `SkinPack::resolve_asset_refs` so aliases pointing to `regions`, chained `aliases`, or sprites defined in a `sprites.hor` sheet (loaded lazily via `SpriteSheetDefinition::open_with_bytes` only when needed) are accepted instead of falsely failing with `"unknown alias target"`.

3. **`crates/horizon-ui/src/skin/renderer.rs`**
   - `SkinRenderer::from_skin` now passes `pack.art_theme()`, `pack.theme_name.as_deref()`, and `filter` (`Filter::Linear` when `pack.metrics.smooth == Some(true)`, else `Filter::Nearest`) into `load_sheet` / `ArtCache`.
   - `load_sheet` validates that when `!sheet.themes.is_empty()` and an `art` theme is selected, `sheet.themes.contains_key(art)` (matching C# `UISkin.Loading.cs:388-389`).
   - `sprite_of` now builds `frames` from `definition.frame_count().max(1)`, validates every frame rectangle (not only frame 0) against `(0..=size.x + 0.5, 0..=size.y + 0.5)`, and sets `source = frames[0]` so playback order respects `frame_indices`.

## Shipped-Asset Checks vs General Loader Rules

- `Every_sprite_of_a_skin_lies_inside_of_its_picture_with_borders_that_fit` and `A_skin_has_its_credits_next_to_it` are checks of the skins in the repository, `Horizon/Assets/uix` and `Horizon.Testing/Assets/examples/skins`, not general `.hor` format restrictions.
- `SpriteSheetDefinition::load_from_source_with_bytes` accepts extra keys (`template`, `alias`, `trimmed`, `rotated`, `mirror`, `tile`) and does not reject oversized/negative borders or out-of-bounds rectangles at parse time.
- At draw time, `draw_nine_slice` clamps negative and oversized borders to source and destination extents so no negative rects are emitted.

## 19-Test C# Mapping

All 19 tests in `Horizon.Tests/UI/UISkinPackTests.cs` are covered across `crates/horizon-ui/tests/skin_pack.rs`, `crates/horizon-ui/tests/skin_pack_reference.rs`, and `crates/horizon-ui/tests/sonnet_scripted_properties.rs`:

| C# Method | Rust Test(s) | Status |
| :--- | :--- | :--- |
| `There_are_the_skins_that_were_asked_for` | `skin_pack::the_engine_ships_the_flat_skin_and_no_art` | changed (the engine ships only the flat skin, the skins with art are small ones for the tests) |
| `A_skin_says_what_it_is_called_and_which_theme_is_its_usual_one` | `skin_pack::a_skin_says_what_it_is_called_and_which_theme_is_its_usual_one`, `skin_pack_reference::flat_theme_titles_and_usual_first_order_are_distinct` | exact |
| `A_skin_has_its_credits_next_to_it` | `skin_pack::a_skin_with_art_has_its_credits_next_to_it` | exact |
| `The_themes_of_a_skin_are_the_themes_of_its_art` | `skin_pack::the_themes_of_a_skin_are_the_themes_of_its_art` | exact |
| `The_flat_skin_has_its_themes_in_files_the_usual_one_first` | `skin_pack::the_flat_skin_has_its_themes_in_files_the_usual_one_first`, `skin_pack_reference::flat_theme_titles_and_usual_first_order_are_distinct` | exact |
| `Visual_Studios_theme_has_its_own_terminal_colours_and_the_rest_work_theirs_out` | `skin_pack::visual_studios_theme_has_its_own_terminal_colours_and_the_rest_work_theirs_out`, `skin_pack_reference::visual_studio_terminal_has_all_sixteen_named_colors_and_campbell_magenta` | exact |
| `A_theme_may_say_how_round_it_is_and_how_tall_a_row_is` | `skin_pack::a_theme_may_say_how_round_it_is_and_how_tall_a_row_is` | partial (checks parsed `metrics` values rather than `UITheme.Changes.Count`) |
| `Themes_come_from_the_file_and_the_folder_the_usual_one_first_and_a_base_is_known` | `skin_pack::themes_come_from_the_file_and_the_folder_and_a_base_is_known`, `skin_pack_reference::unselected_theme_with_missing_base_fails_on_default_load` | exact |
| `A_palette_of_four_colours_comes_out_whole_and_what_was_written_is_kept` | `skin_pack::a_palette_of_four_colours_comes_out_whole_and_what_was_written_is_kept`, `skin_pack_reference::plain_palette_without_written_colors_keeps_defaults_and_is_dark_matches_luminance` | exact |
| `A_theme_that_says_what_only_a_skin_may_is_refused` | `sonnet_scripted_properties::derived::a_theme_based_on_itself_is_refused_with_the_themes_it_goes_round`, `skin_pack_reference::theme_rejects_skin_only_properties_and_bad_field_types` | exact |
| `A_skin_with_art_has_everything_the_components_ask_for_in_every_theme` | `skin_pack::a_skin_with_art_has_everything_the_components_ask_for_in_every_theme` | exact |
| `Every_sprite_of_a_skin_lies_inside_of_its_picture_with_borders_that_fit` | `skin_pack::every_sprite_of_a_skin_lies_inside_of_its_picture_with_borders_that_fit` | exact |
| `A_pack_borrows_what_it_hasnt_got_at_the_size_that_art_was_drawn_for` | `skin_pack::a_pack_borrows_what_it_hasnt_got_at_the_size_that_art_was_drawn_for` | exact |
| `The_high_resolution_pack_brings_icons_of_its_own` | `skin_pack::the_high_resolution_pack_brings_icons_of_its_own`, `skin_pack_reference::smooth_flag_uses_linear_filtering_while_pixel_skins_stay_nearest` | exact |
| `A_sprite_says_what_to_write_on_it_in_when_its_face_is_not_the_colour_of_the_rest` | `skin_pack::a_sprite_says_what_to_write_on_it_in_when_its_face_is_not_the_colour_of_the_rest` | exact |
| `A_theme_is_a_layer_and_a_sprite_is_in_the_same_place_on_every_one` | `skin_pack::a_theme_is_a_layer_and_a_sprite_is_in_the_same_place_on_every_one`, `skin_pack_reference::the_layers_of_two_themes_render_distinct_pixel_data` | exact |
| A theme is a layer of every themed file of a skin | `skin_pack::a_theme_is_a_layer_of_every_themed_file_of_a_skin`, `skin_pack_reference::the_layers_of_two_themes_render_distinct_pixel_data` | exact |
| `A_sheet_that_falls_back_on_itself_says_so` | `skin_pack_reference::sheet_self_inheritance_and_malformed_fields_fail_cleanly` | exact |
| `The_overlay_and_the_editor_have_their_layouts` | `skin_pack::the_overlay_and_the_editor_have_their_layouts` | exact |

## Remaining Intentional Differences / Minor Gaps

- `SkinPack` uses a denylist (`SKIN_ONLY_KEYS`) rather than C#'s strict `UITheme.Allowed` allowlist so Rust-specific theme/token keys continue to load.
- `SkinPack` exposes `themes: BTreeMap<String, Value>` rather than a dedicated `UIThemeInfo` record helper.
- `SkinSprite` stores a single uniform `frame_time: f32` rather than per-frame durations from `SpriteDefinition::frame_durations` (preserving the existing public struct layout).
- `SpriteSheetDefinition::resolve` parses frame indices as `u32`, so a negative `#-1` suffix returns `None` instead of C#'s whole-sprite return.

## Verification Logs

Logs under `$env:CARGO_TARGET_DIR\manual-next\skin\` (`C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\skin\`):

- `horizon-atlas-check.log` — `cargo check -p horizon-atlas --lib --locked` — `EXIT=0`
- `horizon-atlas-reference-sheets.log` — `cargo test -p horizon-atlas --test reference_sheets --locked` — `19 passed; 0 failed`, `EXIT=0`
- `horizon-ui-skin-pack-and-reference.log` — `cargo test -p horizon-ui --test skin_pack --test skin_pack_reference --locked` — `skin_pack`: `17 passed; 0 failed`, `skin_pack_reference`: `13 passed; 0 failed`, `EXIT=0`
- `horizon-ui-sonnet-scripted-properties.log` — `cargo test -p horizon-ui --test sonnet_scripted_properties --locked` — `61 passed; 0 failed`, `EXIT=0`
- `wasm-check-horizon-atlas.log` — `cargo check --target wasm32-unknown-unknown -p horizon-atlas --lib --locked` — `EXIT=0`
- `wasm-check-horizon-ui.log` — `cargo check --target wasm32-unknown-unknown -p horizon-ui --lib --locked` — `EXIT=0`

Crosswalk CSV written to `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\skin.csv`.
