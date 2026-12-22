# Frozen native verification, 20 December 2026

| Run | Start | End | Exit |
| --- | --- | --- | --- |
| static | 2026-12-20T17:43:42+02:00 | 2026-12-20T17:45:48+02:00 | 0 |
| all | 2026-12-20T17:45:48+02:00 | 2026-12-20T17:48:13+02:00 | 101 |
| default | 2026-12-20T17:48:13+02:00 | 2026-12-20T17:49:35+02:00 | 101 |
| examples | 2026-12-20T17:49:35+02:00 | 2026-12-20T17:49:55+02:00 | 0 |

| Run | Kind | Harnesses | Passed | Failed | Ignored | Measured | Filtered |
| --- | --- | --- | --- | --- | --- | --- | --- |
| all | native | 150 | 2855 | 13 | 94 | 0 | 0 |
| all | doctest | 23 | 4 | 0 | 18 | 0 | 0 |
| default | native | 150 | 2847 | 14 | 94 | 0 | 0 |
| default | doctest | 23 | 4 | 0 | 18 | 0 | 0 |
| examples | native | 13 | 46 | 0 | 2 | 0 | 0 |
| examples | doctest | 0 | 0 | 0 | 0 | 0 | 0 |

The workspace runs compiled and continued through documentation tests. The custom `host_lifecycle` executable printed SKIPPED in both runs because HORIZON_HOST_LIFECYCLE_DIR was unset. It has no libtest summary and is excluded from these totals. The examples command does not run doctests. There were no GPU, desktop, PTY or benchmark opt-ins. Counts describe executions and overlap across feature configurations.

Both configurations failed the same six targets. The runner exited 1 because both workspace commands returned 101. No compile failure blocked a target. Start with the render workload comparisons, including the scene determinism failure seen only in the default run. That difference alone does not establish a feature dependency. Other failures involve virtual atlas paths, Escape and paste routing, bold geometry, initial scrolling and pointer hit testing.

## Comparison with the earlier native baseline

| Run | Recovered | Still-failing | Unobserved | Ignored | Newly-failing |
| --- | --- | --- | --- | --- | --- |
| all | 86 | 0 | 2 | 0 | 13 |
| default | 87 | 0 | 2 | 0 | 14 |
| examples | 1 | 0 | 0 | 0 | 0 |

Matching uses package, target path and full test name from `target/astra-integration/native-baseline/*-failures.tsv`. Newly failing means absent from that failure list, including added tests. Two earlier names are absent from each workspace run, `an_answer_of_the_server_that_failed_is_a_request_failure_not_a_change` and `a_larger_resize_makes_a_new_generation_and_a_smaller_one_does_not`. The related current cases `a_rejected_prepare_rename_is_a_request_failure_not_a_change` and `a_resize_to_other_dimensions_makes_a_new_generation_and_the_same_size_does_not` passed. They are excluded from the exact-name recovery count.

## Failures

Line numbers refer to the named stdout log. Each entry shows the first recorded panic across runs. See the per-run failure files for exact values.

- `horizon` / `render_workloads` / `batches::tests::scrolling_by_replay_is_the_same_frame_as_painting_with_the_scroll` (all L597, default L603)

  tests/render_workloads/batches.rs:344:17: assertion `left == right` failed: scroll 0: replay_translated differs from direct left: 6455146436606937497 right: 6413934773650022071
- `horizon` / `render_workloads` / `batches::tests::every_way_of_showing_the_unmoving_list_makes_the_same_canvas` (all L598, default L596)

  tests/render_workloads/batches.rs:315:13: assertion `left == right` failed: replay differs from direct left: 6455146436606937497 right: 6413934773650022071
- `horizon` / `render_workloads` / `editor::tests::a_warm_scrolled_editor_paints_what_a_new_editor_paints_at_the_same_place` (all L601, default L600)

  tests/render_workloads/editor.rs:294:17: assertion `left == right` failed: wrap false step 0 left: 11283852632233817802 right: 9448016204152256966
- `horizon` / `render_workloads` / `compositor::tests::retained_and_immediate_make_the_same_canvas_content` (all L603, default L602)

  tests/render_workloads/compositor.rs:221:13: assertion `left == right` failed: Nothing left: 13998006915456546550 right: 12168987148312335040
- `horizon` / `render_workloads` / `editor::tests::the_three_ways_of_showing_an_edit_agree` (all L605, default L604)

  tests/render_workloads/editor.rs:336:17: assertion `left == right` failed: wrap false frame 0 warm/new left: 13089802589745666586 right: 12948844218306250291
- `horizon-atlas` / `reference_aseprite_tileset` / `content::a_sheet_definition_reads_the_external_tileset_through_the_source` (all L785, default L792)

  crates/horizon-atlas/tests/reference_aseprite_tileset.rs:358:85: called `Result::unwrap()` on an `Err` value: Io("art/sheet.hor: bundle/art/sheet.hor: not found; art/sheet.hor: not found")
- `horizon-atlas` / `reference_aseprite_tileset` / `content::a_virtual_source_resolves_the_external_tileset_once_for_frames_and_sheets` (all L786, default L791)

  crates/horizon-atlas/tests/reference_aseprite_tileset.rs:298:79: called `Result::unwrap()` on an `Err` value: Io("art/map.aseprite: bundle/art/map.aseprite: not found; art/map.aseprite: not found")
- `horizon-ui` / `control_interaction` / `escape_key_event_uses_precedence_and_owner_capture` (all L3054, default L3055)

  crates/horizon-ui/tests/control_interaction.rs:126:5: assertion `left == right` failed left: "hello漢" right: "hello"
- `horizon-ui` / `reference_bold_text` / `bold_width_affects_wrapping_like_paint_and_hit_geometry` (all L3252, default L3253)

  crates/horizon-ui/tests/reference_bold_text.rs:123:5: bold overhang must participate in wrapping: plain=Vec2(66.41797, 20.327345) bold=Vec2(66.96797, 20.327345) wrap_width=70.555466
- `horizon-ui` / `reference_bold_text` / `bold_overhang_is_applied_once_per_contiguous_bold_sequence_not_per_word` (all L3254, default L3255)

  crates/horizon-ui/tests/reference_bold_text.rs:97:5: adjacent plain spans must not absorb/drift bold overhang: mixed_delta=-3.387497 delta=0.55000305
- `horizon-ui` / `reference_upstream_fixes` / `scroll_panel_scroll_into_view_requested_before_first_layout_is_applied` (all L3377, default L3378)

  crates/horizon-ui/tests/reference_upstream_fixes.rs:128:5: assertion `left == right` failed left: 100.0 right: 160.0
- `horizon-ui` / `reference_upstream_fixes` / `hit_test_visible_false_passes_pointer_through_to_underneath` (all L3378, default L3379)

  crates/horizon-ui/tests/reference_upstream_fixes.rs:92:5: assertion `left == right` failed left: [] right: [(WidgetId(4294967296), Pressed)]
- `horizon-ui` / `tree_key_routing` / `treeview_empty_and_nonempty_paste_route_to_owner_key_when_focused` (all L3814, default L3815)

  crates/horizon-ui/tests/tree_key_routing.rs:114:5: assertion failed: actions.iter().any(|a| matches!(a, Action::Custom(s) if s.contains("tree.key:") && s.ends_with(":paste")))
- `horizon` / `render_workloads` / `batches::tests::the_scene_is_deterministic` (default L599)

  tests/render_workloads/batches.rs:327:9: assertion `left == right` failed left: 5796119142710997246 right: 17443827679661256352

## Evidence and reproduction

The checkout at `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust` retained HEAD `b836fc4da375e79f6b0ddab14467a55828926d4a` from 2026-12-20T17:43:42+02:00 to 2026-12-20T17:49:55+02:00. The SHA-256 of the 1020-file source manifests was identical before and after, `0e248644301b88d4e17345a4646ec5682706461541ffe02f0d6c8b575c89da7f`. They cover Rust sources, build scripts, shaders, tests, examples, manifests, lockfiles, source-tree data and resolved literal includes. Documentation, generated output and build artifacts were excluded. The verifier SHA-256 remained `47e80f7d08acc72d5707c139d2775f9a950c4cce1c14531b0274491feae56e82`. Endpoint comparison cannot detect temporary edits reverted during the run.

The C drive had 73.6 GiB free before and 72.3 GiB after. Tools were cargo 1.100.1 (3acc79c0c 2026-11-05) and rustc 1.100.1 (20ddd0171 2026-11-25) on x86_64-pc-windows-msvc.

Run these commands sequentially from `horizon/rust` with Horizon opt-ins unset. Continue after nonzero exits. To reproduce the separate byte logs, redirect stdout and stderr for each command with a process runner such as Python subprocess.run using binary file handles. The local wrapper `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\draft-a0\frozen.py` performs the full sequence and creates a new timestamped directory.

```powershell
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$logs = Join-Path $env:CARGO_TARGET_DIR ("native-frozen-" + (Get-Date -Format yyyyMMdd-HHmmss))
New-Item -ItemType Directory -Path "$logs\static", "$logs\logs" | Out-Null
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -Static -Jobs 3 -KeepGoing -LogDir "$logs\static"
cargo test --locked --workspace --all-features --no-fail-fast
cargo test --locked --workspace --no-fail-fast
cargo test --locked -p horizon --examples --no-fail-fast
```

All logs are under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-174342`. See `results.json` for commands and exits, `meta/` for fingerprints and versions, `logs/<run>.stdout.log` and `logs/<run>.stderr.log` for the raw streams, and `<run>-harnesses.tsv`, `<run>-failures.tsv` and `<run>-comparison.tsv` for per-target counts, errors and name matching. See [static verification](current-static.md) and [previous build failures](native-postrepair.md).

## Second frozen run

| Run | Start | End | Exit |
| --- | --- | --- | --- |
| static | 2026-12-20T18:06:48+02:00 | 2026-12-20T18:08:52+02:00 | 0 |
| all | 2026-12-20T18:08:52+02:00 | 2026-12-20T18:11:44+02:00 | 101 |
| default | 2026-12-20T18:11:44+02:00 | 2026-12-20T18:13:40+02:00 | 101 |
| examples | 2026-12-20T18:13:40+02:00 | 2026-12-20T18:14:06+02:00 | 0 |

| Run | Kind | Harnesses | Passed | Failed | Ignored | Measured | Filtered |
| --- | --- | --- | --- | --- | --- | --- | --- |
| all | native | 157 | 2933 | 4 | 94 | 0 | 0 |
| all | doctest | 23 | 4 | 0 | 18 | 0 | 0 |
| default | native | 157 | 2926 | 4 | 94 | 0 | 0 |
| default | doctest | 23 | 4 | 0 | 18 | 0 | 0 |
| examples | native | 13 | 51 | 0 | 2 | 0 | 0 |
| examples | doctest | 0 | 0 | 0 | 0 | 0 | 0 |

The custom `host_lifecycle` executable reported SKIPPED in both workspace runs because its opt-in directory was unset. It is excluded from libtest totals. No compilation errors blocked a target.

All 13 previous all-feature failures and all 14 previous default failures passed under the same names. Four UI tests failed in both runs. Of these, the closing modal failure also appeared in the original native baseline. The wrapper exited 1 because both workspace commands exited 101. No source edits or retries occurred during the run.

### Failure comparison with the first freeze

| Package | Target | All-features | Defaults | Examples |
| --- | --- | --- | --- | --- |
| horizon | render_workloads | 5 ok | 6 ok | - |
| horizon-atlas | reference_aseprite_tileset | 2 ok | 2 ok | - |
| horizon-ui | control_interaction | 1 ok | 1 ok | - |
| horizon-ui | reference_bold_text | 2 ok | 2 ok | - |
| horizon-ui | reference_upstream_fixes | 2 ok | 2 ok | - |
| horizon-ui | tree_key_routing | 1 ok | 1 ok | - |
| horizon-ui | control_geometry | 2 new failures | 2 new failures | - |
| horizon-ui | sonnet_property_help | 1 new failure | 1 new failure | - |
| horizon-ui | text_trim_reference | 1 new failure | 1 new failure | - |

- all L2998 `horizon-ui` / `tests\control_geometry.rs` / `a_modal_dialog_keeps_press_release_and_wheel_from_what_is_behind_it_to_the_end` crates\horizon-ui\tests\control_geometry.rs:1742:5: nothing reached what is behind while it went: ["press", "release", "wheel", "press", "release", "wheel"]
- all L3000 `horizon-ui` / `tests\control_geometry.rs` / `a_press_outside_a_popup_dismisses_it_and_neither_it_nor_its_release_reaches_what_is_behind` crates\horizon-ui\tests\control_geometry.rs:1801:5: the press and its release are the popup's: ["release"]
- all L3425 `horizon-ui` / `tests\sonnet_property_help.rs` / `every_property_a_kind_takes_says_what_it_does` crates\horizon-ui\tests\sonnet_property_help.rs:24:5: nothing to say about dock_workspace.chrome_style
- all L3652 `horizon-ui` / `tests\text_trim_reference.rs` / `icon_markup_tokens_are_not_split_and_links_measure` crates\horizon-ui\tests\text_trim_reference.rs:60:13: assertion failed: plain.contains('\u{2026}')
- default L2986 `horizon-ui` / `tests\control_geometry.rs` / `a_press_outside_a_popup_dismisses_it_and_neither_it_nor_its_release_reaches_what_is_behind` crates\horizon-ui\tests\control_geometry.rs:1801:5: the press and its release are the popup's: ["release"]
- default L2992 `horizon-ui` / `tests\control_geometry.rs` / `a_modal_dialog_keeps_press_release_and_wheel_from_what_is_behind_it_to_the_end` crates\horizon-ui\tests\control_geometry.rs:1742:5: nothing reached what is behind while it went: ["press", "release", "wheel", "press", "release", "wheel"]
- default L3418 `horizon-ui` / `tests\sonnet_property_help.rs` / `every_property_a_kind_takes_says_what_it_does` crates\horizon-ui\tests\sonnet_property_help.rs:24:5: nothing to say about dock_workspace.chrome_style
- default L3645 `horizon-ui` / `tests\text_trim_reference.rs` / `icon_markup_tokens_are_not_split_and_links_measure` crates\horizon-ui\tests\text_trim_reference.rs:60:13: assertion failed: plain.contains('\u{2026}')

### Original native baseline by exact package, target and test name

| Run | Recovered | Still-failing | Unobserved | Ignored | Newly-failing |
| --- | --- | --- | --- | --- | --- |
| all | 85 | 1 | 2 | 0 | 3 |
| default | 86 | 1 | 2 | 0 | 3 |
| examples | 1 | 0 | 0 | 0 | 0 |

For individual names, see the three `*-frozen-comparison.tsv` files for the first freeze and `*-comparison.tsv` for the original baseline. The `*-harnesses.tsv` files include empty harnesses and doctests. The `*-failures.tsv` files reference the raw stdout lines. Complete stdout and stderr are in `logs/<run>.stdout.log` and `logs/<run>.stderr.log`. See `results.json` and `meta/` for the commands, exit codes and source manifests.

The run started at 2026-12-20T18:06:47+02:00 in `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust` with HEAD `b836fc4da375e79f6b0ddab14467a55828926d4a`. The initial source manifest covered 1032 files and had SHA-256 `b2f0c8417f3792a05036e2f43de018c1796e41bf732af32b4d6da6661e417175`. The verifier SHA-256 was `47e80f7d08acc72d5707c139d2775f9a950c4cce1c14531b0274491feae56e82`. Tools were cargo 1.100.1 (3acc79c0c 2026-11-05) and rustc 1.100.1 (20ddd0171 2026-11-25) on x86_64-pc-windows-msvc.

Evidence is in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647`. Each process had its own scratch profile under `profiles/<run>` for HOME, USERPROFILE, roaming and local application data, XDG directories and temporary files. CARGO_HOME and RUSTUP_HOME were pinned to the existing installations, and the shared C target was reused. No Horizon opt-ins were set.

HEAD, source fingerprint and verifier matched at 2026-12-20T18:14:06+02:00. The manifest includes Rust, WGSL, manifests, locks, examples, test data and resolved literal includes. It excludes documentation and generated build output. Free space on C went from 68.5 to 66.1 GiB.

From `horizon/rust`, use the saved wrapper for a fresh timestamped run. It checks free space before each stage and records process exits, separate binary streams and the source manifests.

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
python -u "$env:CARGO_TARGET_DIR\draft-a0\followup.py"
```

In order, the four commands were

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1 -Static -Jobs 3 -KeepGoing -LogDir C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647\static
cargo test --locked --workspace --all-features --no-fail-fast
cargo test --locked --workspace --no-fail-fast
cargo test --locked -p horizon --examples --no-fail-fast
```
