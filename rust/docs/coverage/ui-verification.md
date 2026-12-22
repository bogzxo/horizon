# Horizon UI verification ledger (focused integration targets)

Date: 2026-12-20 (SAST). Verification-only pass on current shared tree. No source/tests/manifests/scripts changed; no timing/GPU/app/local desktop runs.

## Target discovery (requested lists)

Requested (latest): `reference_upstream_fixes reference_bold_text table_hit_mapping list_motion menu_motion tree_geometry_regression tree_key_routing dock_chrome control_interaction dialog_validation tooling_reference reference_fluid_ui reference_modal_commands touch_routing notification_motion`

- Existing (15, all present): `reference_upstream_fixes`, `reference_bold_text`, `table_hit_mapping`, `list_motion`, `menu_motion`, `tree_geometry_regression`, `tree_key_routing`, `dock_chrome`, `control_interaction`, `dialog_validation`, `tooling_reference`, `reference_fluid_ui`, `reference_modal_commands`, `touch_routing`, `notification_motion`.
- Absent: none from this list (`dock_chrome` exists now).

## Environment (set per shell, every job)

- CWD before Cargo: `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust`
- `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`
- `CARGO_BUILD_JOBS=3`
- `CARGO_INCREMENTAL=0`
- `Path=$env:USERPROFILE\.cargo\bin;$env:Path` (Cargo: `%USERPROFILE%\.cargo\bin\cargo`)

## Integrated native job (one invocation)

Command:

```powershell
$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'; $env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"; $pwd.Path; $env:CARGO_TARGET_DIR; & "$env:USERPROFILE\.cargo\bin\cargo" test --locked -p horizon-ui --test reference_upstream_fixes --test reference_bold_text --test table_hit_mapping --test list_motion --test menu_motion --test tree_geometry_regression --test tree_key_routing --test dock_chrome --test control_interaction --test dialog_validation --test tooling_reference --test reference_fluid_ui --test reference_modal_commands --test touch_routing --test notification_motion --no-fail-fast
```

Log (unique, C): `C:\Users\bogdan\AppData\Local\Temp\horizon_ui_verification_20261220_integrated_native.txt`

Outcome: **FAILED (test-target compile errors)**. Exit code 1. No `test result:` lines observed; **no pass/fail totals**.

Exact diagnostics:

- `crates\horizon-ui\tests\notification_motion.rs:12:25` `error[E0063]: missing fields `eraser`, `kind` and `tilt` in initializer of `horizon_input::Pointer``
- `crates\horizon-ui\tests\notification_motion.rs:23:11` `error[E0616]: field `events` of struct `InputState` is private`
- `crates\horizon-ui\tests\notification_motion.rs:79:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:81:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:105:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:107:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:226:21` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- Summary: `error: could not compile \`horizon-ui\` (test "notification_motion") due to 7 previous errors`
- `crates\horizon-ui\tests\dock_chrome.rs:136:16` `error[E0618]: expected function, found `DockHost`` (local `let mut dock = DockHost::new()` at line 114 shadows helper `fn dock(ui:&Ui,id:WidgetId)->&DockHost` at line 46; call `dock(&ui, id)` at 136)
- `crates\horizon-ui\tests\dock_chrome.rs:139:18` `error[E0618]: expected function, found `DockHost`` (same shadowing; call at 139)
- Summary: `error: could not compile \`horizon-ui\` (test "dock_chrome") due to 2 previous errors; 1 warning emitted`
- Cargo: `warning: build failed, waiting for other jobs to finish...`

## Integrated wasm32 check job (one invocation, all UI test sources)

Command:

```powershell
$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'; $env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"; $pwd.Path; $env:CARGO_TARGET_DIR; & "$env:USERPROFILE\.cargo\bin\cargo" check --locked -p horizon-ui --tests --target wasm32-unknown-unknown
```

Log (unique, C): `C:\Users\bogdan\AppData\Local\Temp\horizon_ui_verification_20261220_integrated_wasm.txt`

Outcome: **FAILED (test-target compile errors)**. Exit code 1. No test execution (`check` only).

Exact diagnostics:

- `crates\horizon-ui\tests\notification_motion.rs:12:25` `error[E0063]: missing fields `eraser`, `kind` and `tilt` in initializer of `horizon_input::Pointer``
- `crates\horizon-ui\tests\notification_motion.rs:23:11` `error[E0616]: field `events` of struct `InputState` is private`
- `crates\horizon-ui\tests\notification_motion.rs:79:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:81:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:105:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:107:14` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- `crates\horizon-ui\tests\notification_motion.rs:226:21` `error[E0616]: field `swipe_offset` of struct `NotificationCard` is private`
- Summary: `error: could not compile \`horizon-ui\` (test "notification_motion") due to 7 previous errors`

No other `error: could not compile` lines observed in the wasm `--tests` log.

## Requested-test status (integrated)

- **Native:** compile-failed test targets = `notification_motion` (7 errors), `dock_chrome` (2 errors). No tests executed; no pass/fail totals.
- **wasm32 (`--tests`):** compile-failed test target = `notification_motion` (7 errors). No other test target reported as failing to compile in log.
- **Not runnable as passing evidence this pass:** full requested set has no green totals because native command failed at compile stage (`dock_chrome`/`notification_motion`); wasm check also red due to `notification_motion`.

## Pending / actionable handoffs

1. **`crates/horizon-ui/tests/notification_motion.rs` owner:** update test to current `horizon_input::Pointer` initializer (missing `eraser, kind, tilt` at line 12), current `InputState` event injection API (`events` field is private at line 23), and current `NotificationCard` swipe-offset access (private field at 79/81/105/107/226) or use public API. Blocks native+wasm.
2. **`crates/horizon-ui/tests/dock_chrome.rs` owner:** resolve name shadowing (`let mut dock = DockHost::new()` shadows helper fn `dock(...)`; calls at 136/139). Blocks native.
3. After fixes, rerun the same two integrated commands and record real per-test pass/fail totals.

## Prior notes (preserved context)

- Earlier 2026-12-20 partial run (5-test native + 5-test wasm commands) logged at `C:\Users\bogdan\AppData\Local\Temp\horizon_ui_verification_20261220_native.txt` / `..._wasm.txt` showed different blockers at that moment (`tooling_reference.rs` borrow E0499/E0502 at 1486-1499; `menu_motion.rs` E0283 `"Ctrl+N".into()` at line 8 on wasm). Those specific errors did **not** reproduce in the integrated runs above; current integrated blockers are `notification_motion.rs` and `dock_chrome.rs` as listed.
## 2026-12-20 scripted layout and pointer follow-up

The focused native runs used `cargo test --locked -p horizon-ui --no-fail-fast` with one `--test` per target below. The default and `--all-features` runs each passed 75 tests. `cargo check --locked -p horizon-ui --all-features --target wasm32-unknown-unknown` with the same test targets passed. Wasm coverage is compilation only. Logs are in the C target directory under `draft-a1/r4.log`, `r5.log` and `r6.log`. These runs preceded the chooser follow-up.

| Target | Passed per configuration | Reference and behavior |
| --- | ---: | --- |
| control_geometry | 43 | Dialog exit keeps the pointer barrier separate from keyboard focus. A dismissal consumes the matching release across removal, reopening and reduced motion. Other buttons remain usable. |
| ui_window_scope | 9 | Closing descendants leave focus traversal and the original focus returns. |
| sonnet_property_help | 4 | Both dock chrome spellings have help. |
| text_trim_reference | 6 | UITextTrim.cs borrows fitting text within half a pixel. The original linked icon string measured 138.005 px at 16 px and fits 140 and 155. Longer linked text must truncate at all four widths. Cuts preserve graphemes and markup tokens. |
| rich_text_contracts | 9 | Rich text and Markdown contracts. |
| script_screen_contracts | 4 | UIScriptedLayout.cs and UIScriptedScreens.cs cover key fallback, failing views and pages, the shipped Hello layout and a resize hook added to the gallery source. Rootless Rust layouts use the viewport for the room C# gets from its module root. |

TitleBar.cs uses a horizontal child stack even when spacing and stretch are omitted. The Hello layout hits File at x=55 for both widths. Table.cs uses a fixed 8 logical pixel pad, half-pad clipping and ties-to-even placement for literal header and body text. Theme sizing comes through the table text factor. These checks do not compare table pixels.

The next default native run passed `chooser_interaction` (6), `menu_motion` (3), `panel_localization` (6) and `sonnet_scripted_properties` (61), logged in `draft-a1/chooser1.log`. The UIChooser.cs base updater retains typed filters and prefix results and rejects changes after close. Rust callers supply provider results by generation. Provider scheduling stays with the host. This run preceded a correction to accept matching results after a pending Enter without another keypress. That correction and its updated test await validation. No off-thread scheduling or platform input was tested.

## Deferred Enter and TabStrip tear-off follow-up

The pending chooser correction above passed. In `chooser_interaction`, a single Enter while a search is pending produces no stale action. After the matching generation arrives, the next UI update emits exactly one submission. C# `UIChooser.cs` runs the provider off-thread. The Rust widget accepts host-supplied results so the same UI code works on Wasm. The test exercises submission timing and leaves provider scheduling unverified.

`AppleTabsAndTitleBarTests.TabStrip_tear_off_fires_move_cancel_and_drop_across_vertical_threshold` maps to `tab_tear_reference` through retained UI input. Like `TabStrip.cs`, the strip starts a preview beyond 26 logical units from either edge, keeps reporting movement until within 22 units inclusive, and allows another tear during that drag. Returning cancels the preview without releasing capture. Pointer cancellation ends the drag. Releasing a torn tab drops at the release position without selecting it. An ordinary click selects on release.

Call `set_tear_off_tracking(true)` on a TabStrip and drain `take_tear_off_events()` each update for `TabTearEvent::Move`, `Cancel` and `Drop`. Preview events use UI coordinates. The stream is opt-in to avoid retaining moves in applications that only consume `take_tab_events()`. Keep a single detach handler on `TabEvent::TearOff` and use preview Drop only to clear the preview. No sample was changed or run.

The six targets were `chooser_interaction` (6), `menu_motion` (3), `script_screen_contracts` (4), `tab_tear_reference` (3), `table_form_contracts` (23) and `window_contracts` (9). Each command used one `--test` per target. Logs are under `HorizonNativePhase1/draft-a1` on C.

- `cargo test --locked -p horizon-ui --no-fail-fast` passed 48/48 in `tear-1.log`.
- Adding `--all-features` passed 48/48 in `tear-2.log`.
- `cargo check --locked -p horizon-ui --all-features --target wasm32-unknown-unknown` exited 0 in `tear-wasm.log`. This checks test sources only.

No new script or menu failures surfaced in this set. It excludes rich-text rendering, browser execution and physical pointer input.
