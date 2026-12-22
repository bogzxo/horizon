# Portable 2D graphics menu contract

Production fixes and contract tests covering `src/graphics_menu/{model,rows,prefs,launch,sheet}.rs`, `tests/graphics_menu_contract.rs`, and the portable 2D subset of C# `GraphicsChoicesTests`, `GameGraphicsTests`, and `GraphicsMenuTests`. Existing `tests/graphics_menu.rs` and `tests/graphics_2d_reference.rs` were left untouched.

## Production fixes implemented

- **`src/graphics_menu/model.rs`**:
  - Added explicit saved-choice tracking (`chosen_saved: BTreeSet<String>`) with `is_chosen`, `mark_chosen`, `clear_chosen`, `chosen_values`, `serialize_chosen`, and `apply_saved_values`, matching C# `GraphicsPreferences.Chosen` semantics without breaking existing `stage`/`apply_values`/`serialize` callers.
  - Added `Settings::set_choice_unavailable(id, index, reason)` for runtime capability updates without rebuilding widgets.
- **`src/graphics_menu/prefs.rs`**:
  - Fixed the lossy `RenderScalePolicy2D::Adaptive -> "Density"` bug: `Adaptive` now saves as `"Adaptive"` and loads back with `"Adaptive"`.
  - Round-trips `adaptiveTargetGpuMs` (exact C# `RenderScalePreferences` key) plus all full Rust `AdaptiveRenderScale` fields (`adaptiveMinScale`, `adaptiveMaxScale`, `adaptiveInitialScale`, `adaptiveStep`, `adaptiveMaxStepDown`, `adaptiveMaxStepUp`, `adaptiveScaleDownThresholdRatio`, `adaptiveScaleUpThresholdRatio`, `adaptiveScaleDownSamples`, `adaptiveScaleUpSamples`, `adaptiveScaleDownCooldownFrames`, `adaptiveScaleUpCooldownFrames`, `adaptiveSmoothing`, `adaptiveMaxValidGpuMs`). Clears stale `adaptive*` keys when switching back to a non-`Adaptive` policy and clears `adaptiveInitialScale` when `None`.
  - Preserves unknown keys in valid existing `renderScale` / `display` HIDL objects via `merge_object`.
  - Refuses to overwrite malformed existing `renderScale` / `display` files on save, reporting the file path in the error.
  - Uses order-independent `same_object` comparison so no-op saves leave comments and formatting byte-for-byte untouched.
- **`src/graphics_menu/rows.rs`**:
  - Integrated `RenderScalePolicy2D::Adaptive` as a user-facing choice appended at index `4` (`POLICIES = ["Native", "Automatic", "Manual", "By density", "Adaptive"]`), preserving existing indices `0..=3` (`By density` stays `3`, `tests/graphics_menu.rs` `rig.pick("policy", 3)` stays valid) and preserving full `AdaptiveRenderScale` bounds through `rows::wanted`. `launch.rs` accepts `"adaptive"` (case-insensitive) via `rows::POLICIES`.
  - Added `rows::refresh_capabilities(settings, monitors, options, running)` to update `Exclusive` mode availability and monitor/resolution/refresh lists in place.
- **`src/graphics_menu/launch.rs`**:
  - Added `Project::validate_catalog()` (called from both `Project::load` and `Project::validate`): validates `defaultPreset` existence, preset names (`1–96 UTF-8 bytes`, trimmed, no control chars), canonical 2D catalog IDs (`MONITOR`, `MODE`, `RESOLUTION`, `REFRESH`, `VSYNC`, `FPS_CAP`, `POLICY`, `SCALE`, `SHORT_EDGE`, `SCALER`, `SHARPNESS`, `FXAA`, `COMPOSITION`), and finite numeric values.
  - Updated preset-name errors to explicitly state `"1–96 UTF-8 bytes"` while preserving `'{name}'`.
  - Added file path context (`path.display()`) to `Project::load` and `Launch::load_with` saved-file parse/validation errors.
  - `Launch::install` now marks loaded saved-file keys via `staged.mark_chosen(id)` so default-equal saved values survive future round-trips.
- **`src/graphics_menu/sheet.rs`**:
  - **Fixed real desktop layout bug caught by pointer test**: `GraphicsMenu::new` initialized `narrow = Some(false)` while `compositor.screen()` was `0x0` (clamping `ScrollPanel` height to `80.0`), so `update()` never re-ran `layout()` on the first wide desktop frame (`>= 900px`). Added `layout_size: Option<(u32, u32)>` so `update()` re-lays out whenever the rounded screen size or narrow breakpoint changes.
  - **Fixed footer overflow/overlap across sizes**: proportional footer button widths `[1.35, 0.9, 0.9, 0.9]` with `6px` gap inside `inner` and exact `scroll_height = (height - 2*PAD - 110).max(18)` keep all 4 footer buttons (`Reset defaults`, `Discard`, `Apply`, `Close`) strictly inside `sheet` with zero pairwise overlap across `1600x900`, `1280x800`, `800x600`, `533x300`, `360x640`, and `300x240` (previously `414 > 408` even on desktop).
  - Added `GraphicsMenu::handle_gamepad(&mut self, compositor, input)` using `GamepadInput::RightBumper` / `LeftBumper` (wrapping preset cycling, focusing the chosen preset button) and explicitly suppressing `GamepadKind::Keyboard` virtual pads.
  - Added `GraphicsMenu::set_options(&mut self, compositor, options)` and updated `set_monitors` to refresh runtime capabilities via `rows::refresh_capabilities` without rebuilding rows or moving focus/scroll.
  - Added `GraphicsMenu::preview_preset(&self, compositor)` and `seen_preset_focus` tracking so focusing a preset button previews its description in the status line without staging or mutating `Custom`.

## C# `GraphicsMenuTests` review (34 test methods)

The crosswalk proposed 31 of 34 C# `GraphicsMenuTests` methods as portable UI parity. Detailed review of all 34 methods:

### Excluded / platform-only or 3D-specific (3+ methods)
- `Frame_generation_preserves_the_specific_provider_or_dependency_reason` — 3D frame generation / vendor provider dependency reasons (out of portable 2D scope).
- `Running_facts_fit_their_measured_text_when_reconstruction_changes` — 3D temporal reconstruction text layout (out of portable 2D scope).
- `Under_Hex_apply_saves_for_the_next_start_and_every_part_of_the_sheet_agrees` — Hex host / 3D restart-required apply flow (out of portable 2D scope).
- Note: `A_blocked_restart_disables_apply_and_says_why`, `Restart_features_show_separate_requests_and_dependency_reasons`, `Pending_state_help_and_control_agree_on_a_restart_only_row`, `Apply_restarts_and_discard_drops_what_waits`, and `A_game_that_cannot_restart_says_the_change_waits_for_next_launch` also depend on C#'s 3D restart-required host model; every 2D row applies live. `Dispose_takes_the_menu_and_its_hint_out_of_the_compositor` has no separate hint module in Rust.

### Covered in `tests/graphics_menu_contract.rs` (20/20 PASS, default features)
- `An_unavailable_setting_is_disabled_with_its_reason` — `runtime_capability_refresh_updates_unavailable_reasons_without_rebuilding_or_losing_focus` + `selector_left_and_right_end_clicks_step_over_an_unavailable_choice_and_say_why`.
- `A_click_on_the_toggle_and_on_either_end_of_a_selector_does_it_once_and_selects_it` — `pointer_click_toggles_vsync_and_applies_via_actual_ui_compositor` + `selector_left_and_right_end_clicks_step_over_an_unavailable_choice_and_say_why`.
- `Down_and_Tab_visit_every_control_once_in_reading_order_and_scroll_each_into_view` — `down_tab_shift_tab_and_up_visit_every_control_in_reading_order_and_scroll` + `keyboard_and_gamepad_navigation_visit_rows_scroll_into_view_and_preview_presets`.
- `Shift_Tab_and_Up_go_back_one_control_each` — `down_tab_shift_tab_and_up_visit_every_control_in_reading_order_and_scroll` (exact).
- `A_pads_bumpers_step_through_the_presets_and_select_the_one_chosen` — `gamepad_bumpers_cycle_presets_and_keyboard_gamepad_is_suppressed` (exact, `LeftBumper`/`RightBumper`).
- `A_keyboard_read_as_a_pad_does_not_step_or_press_twice_or_shut_the_sheet` — `gamepad_bumpers_cycle_presets_and_keyboard_gamepad_is_suppressed` (partial: keyboard-backed virtual pad suppressed in `handle_gamepad`).
- `Walking_down_with_a_pad_moves_through_the_sheet_and_never_leaves_it` — `keyboard_and_gamepad_navigation_visit_rows_scroll_into_view_and_preview_presets` (weak: interleaved Tab + DPadDown).
- `Focusing_Low_explains_the_preview_without_applying_it_to_Custom` — `keyboard_and_gamepad_navigation_visit_rows_scroll_into_view_and_preview_presets` (partial: `Balanced` preset focus preview without staging).
- `The_footer_buttons_never_overlap_stay_in_the_sheet_and_fit_their_words` — `footer_buttons_never_overlap_and_stay_inside_sheet_across_sizes` (partial: non-overlap + inside sheet verified across 6 sizes; font-metric word fit not measured here).

### Remaining portable UI / follow-up notes
- Row control width detail: `NAME_WIDTH (160) + spacing (8) + CONTROL_WIDTH (232) = 400` exceeds `inner - 12 = 396` by 4px into the right scrollbar gutter; `selector_left_and_right_end_clicks_step_over_an_unavailable_choice_and_say_why` clicks 20px inside each edge.
- Inline comment preservation on modified HIDL writes requires `horizon_hidl::write_data` support (outside ownership); no-op saves (even reordered keys) preserve comments verbatim, and unknown keys survive modified saves.
- Existing `tests/graphics_menu.rs` re-run hit a concurrent mid-edit error in `crates/horizon-ui/src/layout_script/live.rs:614` (`scale` type annotation); re-run once settled.

## Verification

Environment per process: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`. All storage fixtures use isolated `MemoryStorage`; no real user data, no OS input automation, no GPU.

| Check | Command | Free mem (phys / virt) | Result | Log |
| --- | --- | --- | --- | --- |
| Native default features (`owner24b`) | `cargo test -p horizon --locked --test graphics_menu_contract` | 12.09 / 10.14 GiB | **Exit 0: 20 passed, 0 failed, 0 ignored (0.29s)** | `manual-next/owner24b/native-graphics_menu_contract.log` |
| Wasm check default features (`owner24b`) | `cargo check -p horizon --target wasm32-unknown-unknown --locked --test graphics_menu_contract` | 10.98 / 8.90 GiB | **Exit 0** | `manual-next/owner24b/wasm-graphics_menu_contract.log` |
| Existing `graphics_menu` default features (`owner24b`) | `cargo test -p horizon --locked --test graphics_menu` | 12.33 / 10.21 GiB | Exit 101: unrelated mid-edit error in `crates/horizon-ui/src/layout_script/live.rs:614` (`scale` type annotation, untouched) | `manual-next/owner24b/native-graphics_menu.log` |

Crosswalk rows written to `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner24.csv` (14 rows) and `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner24b.csv` (6 rows), exact header from `docs/coverage/crosswalk/manual-mappings.csv`.

## Intentional differences and remaining gaps

- **HIDL comment preservation on modified files**: no-op saves (including reordered keys) preserve comments verbatim, and unknown keys survive modified saves, but preserving inline comments when rewriting modified values requires `horizon_hidl::write_data` support (outside ownership).
- **Existing `tests/graphics_menu.rs`**: re-run once `crates/horizon-ui/src/layout_script/live.rs:614` settles.
