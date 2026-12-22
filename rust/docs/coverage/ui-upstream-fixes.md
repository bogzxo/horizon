# Horizon UI Upstream Fixes (C# reference parity)

Scope: compared `Horizon.Tests/UI/HorizonUIUpstreamFixesTests.cs`, `AppleSpringsAndSheetsTests.cs`, and `AppleTabsAndTitleBarTests.cs` against current Rust production source/tests in `horizon-ui`.

## Current status (reconciled)

| C# case | Rust status | Evidence / ownership | Gaps / next owner |
|---|---|---|---|
| `IsHitTestVisible=false` lets filled panel pass hits through | Present & executed | `crates/horizon-ui/src/widget.rs`, `crates/horizon-ui/src/runtime.rs`, `crates/horizon-ui/tests/reference_upstream_fixes.rs` (`hit_test_visible_false_passes_pointer_through_to_underneath`). | Verified earlier (`5/5`, `manual-next\heliumStack\reference_upstream_fixes.log`); not re-run in this batch due to external `layout_script/live.rs:614` blocker. |
| `TextBox.OnEscape` invokes `TakeKey` then `OnEscapePressed` | Present (API/behavior in source) | `crates/horizon-ui/src/controls.rs` (`TextBox::{set_take_key,set_on_escape_pressed,on_escape}`). | Missing focused Rust regression matching C# test shape. Owner: `controls.rs`. |
| `TreeView` receives paste via `OnKey` (`TakesEmptyPaste`) | Present in source, targeted test added | `crates/horizon-ui/src/tree_widget.rs`; `crates/horizon-ui/tests/tree_key_routing.rs`. | Re-check owned by tree-widget owner. |
| `TitleBar.LeavesFocus` and `Panel.PreserveFocus` public | Missing API/behavior | No `leaves_focus`/`preserve_focus` API found in `panels.rs` or `runtime.rs`. | Coordinate explicit focus-leave/preserve hooks across `panels.rs` and `runtime.rs` if required. |
| `ScrollPanel` retains offset / `ScrollToTop` / `ScrollToEnd` before first layout | Present & executed | `crates/horizon-ui/src/panels.rs`; `crates/horizon-ui/tests/reference_upstream_fixes.rs`. | Verified earlier (`5/5`, `manual-next\heliumStack\reference_upstream_fixes.log`). |
| `VirtualStack.AnchorTo` overrides `StickToEnd` | Present & executed | `crates/horizon-layout/src/lib.rs`, `crates/horizon-ui/src/containers.rs`, `crates/horizon-ui/src/containers/virtual_stack.rs`; `crates/horizon-ui/tests/virtual_stack_reference.rs` (**22/22 PASS**). | None for `anchor_to` precedence. See `docs/coverage/virtual-stack.md`. |
| `VirtualStack` same-frame wheel reveal cancellation (`Ui::update`) | Present & executed | `Widget::cancel_pending_scroll` (`widget.rs`), `Ui::prepare_scroll_inputs` (`runtime.rs`), `VirtualStackView` & `VirtualStackWidget` (`containers.rs`, `containers/virtual_stack.rs`); `virtual_stack_reference.rs` (**22/22 PASS**). | Also verified disabled & covered-sibling isolation (`integrated_disabled_and_covered_wheel_does_not_cancel_pending_reveal`). |
| `VirtualStackView` measured wrap matches painted wrap | Present & executed | `VirtualStackView::measure_row_height` (`font.layout_shared`) & `paint` (`c.text_with` with shared `TextOptions`) verified via `Canvas::quad_geometry()` in `virtual_stack_reference.rs` (**22/22 PASS**). | None for word-wrap geometry. |
| `VirtualStackWidget` global Tab traversal (`Tab`/`Shift+Tab`) & focus leave | Present & executed | `Widget::focus_entered` (`widget.rs`), `route_key` (`runtime.rs`), `focusable_realized_rows` / `plain_tab` / `Focus(false)` (`containers/virtual_stack.rs`); `virtual_stack_reference.rs` (**22/22 PASS**). | Offscreen buffer rows skipped so Tab stays inside viewport bounds. |
| `WindowPanel` exit transparency, mid-close interrupt, reduced motion | Present in source, integrated test added | `crates/horizon-ui/src/panels.rs`; `crates/horizon-ui/tests/window_focus_reference.rs` (`window_exit_transparency_interrupt_disables_leaving_subtree_and_respects_reduced_motion`). | Authored (`basis=read`); compile blocked externally on `crates/horizon-ui/src/layout_script/live.rs:614:17` (`E0282`). |
| Nested layout Tab navigation & inactive-surface `Focus(false)` leave | Present in source, integrated test added | `crates/horizon-ui/tests/window_focus_reference.rs` (`nested_layout_tab_navigation_and_focus_leave_on_inactive_surface`). | Authored (`basis=read`); blocked externally on `layout_script/live.rs:614:17`. |
| Press, release, cancel, and touch tap continuity in nested panel | Present in source, integrated test added | `crates/horizon-ui/tests/window_focus_reference.rs` (`press_release_cancel_and_touch_continuity_in_nested_panel_and_stack`). | Authored (`basis=read`); blocked externally on `layout_script/live.rs:614:17`. |
| Control resize preserves nested child focus & emits `RESIZE_ENDED` once | Present in source, integrated test added | `crates/horizon-ui/tests/window_focus_reference.rs` (`control_resize_preserves_nested_child_focus_and_emits_resize_ended_once`). | Authored (`basis=read`); blocked externally on `layout_script/live.rs:614:17`. |
| Modal `Dialog::sheet` under `TitleBar`, shake settle, focus restore | Present in source, integrated test added | `crates/horizon-ui/tests/window_focus_reference.rs` (`modal_sheet_under_title_bar_shakes_and_restores_focus_on_close`). | Authored (`basis=read`); blocked externally on `layout_script/live.rs:614:17`. |
| `WindowPanel` / `TabStrip` / `TitleBar` / `UiCompositor` contracts | Present & executed | `crates/horizon-ui/tests/window_contracts.rs` (**9/9 PASS**), `crates/horizon-ui/tests/touch_routing.rs` (**25/25 PASS**). | Logs in `manual-next\stackIntegrated2\`. |

## Verification results (`manual-next\stackIntegrated2\`)

Environment for every Cargo invocation: `CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'`, `CARGO_BUILD_JOBS='2'`, `CARGO_INCREMENTAL='0'`, `--locked`, one focused invocation at a time, memory checked before each build (all > 11 GiB free physical, > 8.8 GiB free virtual).

| Command | Exit | Result | Log |
| --- | --- | --- | --- |
| `cargo test -p horizon-ui --test virtual_stack_reference --locked` | `0` | **PASS**: `22 passed; 0 failed; 0 ignored` (1.14s) | `manual-next\stackIntegrated2\virtual_stack_reference.log` |
| `cargo test -p horizon-ui --test touch_routing --locked` | `0` | **PASS**: `25 passed; 0 failed; 0 ignored` (0.27s) | `manual-next\stackIntegrated2\touch_routing.log` |
| `cargo test -p horizon-ui --test window_contracts --locked` | `0` | **PASS**: `9 passed; 0 failed; 0 ignored` (0.22s) | `manual-next\stackIntegrated2\window_contracts.log` |
| `cargo test -p horizon-ui --test window_focus_reference --locked` | `101` | **BLOCKED (external)**: `crates\horizon-ui\src\layout_script\live.rs:614:17` (`E0282`: type annotations needed for `Result<f32, _>`) — prior missing-field error in `window_focus_reference.rs` fixed | `manual-next\stackIntegrated2\window_focus_reference.log` |

Crosswalk rows for the ledger owner: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\stackIntegrated2.csv`.

## Architectural / ownership notes
- `crates/horizon-ui/src/windows.rs` does not exist; `WindowPanel` resides in `crates/horizon-ui/src/panels.rs` (not edited per ownership constraints).
- Once `layout_script/live.rs:614:17` is repaired, re-run `window_focus_reference`, `reference_upstream_fixes`, and `horizon-ui` `wasm32-unknown-unknown` checks (with and without `--features terminal-hidl`).
- Historical evidence note preserved: earlier audit turn had zero Cargo runs; prior `heliumStack` runs remain distinct under `manual-next\heliumStack\`.
