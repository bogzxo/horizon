# 2D opt-in / gated Rust inventory (desktop Windows)

Scope: read-only reconciliation for Horizon phase 1 (2D-relevant) on 2026-12-20 (~19:10 SAST). No tests, apps, Cargo, scripts, GPU runs, or other code/docs were executed or edited for this update. Source counts were verified against `horizon/rust` (excluding `target/` and `mobile/`) and cross-checked verbatim against `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\native-frozen-20261220-180647\static\opt-in-inventory.csv` and `logs\all.stdout.log`.

## Summary totals (reconciled)

| Category | Freeze 2 (`180647`, 18:14 SAST) | Live tree (~19:10 SAST) | Notes |
| --- | ---: | ---: | --- |
| Harness `#[ignore]` — GPU-gated (native) | **66** | **66** | Exact match to `scripts/verify.ps1` `$gpuCases` (10 suites) |
| Harness `#[ignore]` — non-GPU (native) | **28** | **29** | Live tree adds `tests/native_window_contracts.rs:171` (`owned_window_smoke`) |
| Harness `#[ignore]` — examples | **2** | **2** | `examples/editor_tools.rs` (2 live LSP/DAP workflows) |
| **Total harness `#[ignore]`** | **96** (`94` native + `2` examples) | **97** (`95` native + `2` examples) | Prior doc wrongly summed `66 + 30` with `render_workloads` miscounted as 9 instead of 8 |
| Ignored doctests (separate!) | **18** | **18** | Across 5 crates; prior doc falsely claimed 0 ignored doctests |
| Custom non-libtest harness | **1** (`host_lifecycle`) | **1** (`host_lifecycle`) | `Cargo.toml:118-121`, `harness = false`, `required-features = ["editor"]`; prints `SKIPPED` when `HORIZON_HOST_LIFECYCLE_DIR` unset |

**Corrections of prior spurious / stale entries:**
- Removed spurious mention of `horizon-scripting` / `nethost` / `docs/coverage/scripting.md` — **zero** occurrences exist across all `.rs`/`.toml`/`.ps1`/`.sh`/`.csv` files in `horizon/rust` (22 crates in `crates/`), and `docs/coverage/scripting.md` does not exist.
- Fixed `tests/render_workloads.rs` count from **9** to **8**.
- Added the **18** ignored doctests (previously missed).
- Recorded newly added post-freeze-2 ignore `tests/native_window_contracts.rs:171` (`owned_window_smoke`).
- Updated `terminal_transport::profile_lifecycle_is_explicit_and_reports_the_exit` and the 2 `examples/editor_tools.rs` live cases to reflect real passing logs found on C:.

## Known scripts (distinguish; not the same as ordinary `cargo test`)

| Script | What it does | Overlap with ordinary tests |
| --- | --- | --- |
| `scripts/verify.ps1` | Default `-Static`: compile/check only (native default & all-features, root minimal, wasm libs/examples matrix, `wgsl-check`, `gpu-inventory`). Optional `-Test` = `cargo test --workspace` (default features; ignored skipped). Optional `-Gpu` = 66-case native GPU allowlist only (`HORIZON_GPU_TEST=1`, one backend per run, `--ignored --exact --test-threads=1`, no software adapter). | `-Gpu` covers only its 66-case allowlist. |
| `scripts/verify-bridge.ps1` | Builds disposable C# BridgePeer on C:, then runs `cargo test -p horizon-bridge --test csharp_interop -- --ignored --test-threads=1`. | Covers only the 8 `csharp_interop` ignored tests; requires local .NET SDK. |
| `scripts/verify-host.ps1` | Builds `host_lifecycle` and surface probe, runs isolated Surface / Lifecycle / Recovery matrix across requested backends under `Local\HorizonPhase1LiveDesktop`. | Drives custom `harness = false` `host_lifecycle` binary (not libtest). |
| `scripts/verify-desktop.ps1` | Runs 19 desktop app workflows against owned HWNDs in isolated profiles. | Separate from `cargo test`; DX12 19/19 passed. |
| `scripts/verify-document-tabs.ps1` | Runs bounded live `document_tabs` probe (incl. `WM_CLOSE`, two live children, rollback). | Separate from `cargo test`; Dx12 `RESULT PASS`. |

## GPU / WGPU-gated harness `#[ignore]` (66 declared = 66 listed)

Authoritative ledger: [`gpu-verification.md`](gpu-verification.md). Script allowlist: `scripts/verify.ps1` (`$gpuCases`, 10 suites = 132 backend executions).

- **Split evidence (predates 17:08+ edits, RTX 3060 `DiscreteGpu`):**
  - `verify-gpu-matrix-20261220-164418`: Vulkan **66/66 PASS**; DX12 **33/33 PASS** + 33 compile-blocked (`dock_widget.rs` E0424).
  - `verify-gpu-dx12-retry-20261220-170815`: DX12 `adapter-paths` **28/0/0**, `scale-reference` **1/0/0**, `pipeline` **4/0/0**.
  - All 7 historical failures from the earlier 35-case pass are confirmed individually `... ok` across these two runs (exact mapping in [`readiness.md`](readiness.md) Section 2).
- **Not yet run:** single clean full Vulkan+DX12 matrix on final post-18:14 source.

| Suite / package | File(s) | Cases |
| --- | --- | ---: |
| `horizon` / `pipeline` | `src/pipeline2d.rs` | 4 |
| `horizon` / `adapter-paths` | `tests/adapter_paths/{canvas(9),effects(3),particles(4),pipeline(9),srgb(3)}.rs` | 28 |
| `horizon` / `scale-reference` | `tests/scale_reference.rs` | 1 |
| `horizon-graphics` / `device-readback` | `crates/horizon-graphics/src/device/tests.rs` (`--lib`) | 1 |
| `horizon-graphics` / `effects` | `crates/horizon-graphics/tests/effects_reference.rs` | 11 |
| `horizon-graphics` / `canvas` | `crates/horizon-graphics/tests/gpu.rs` | 3 |
| `horizon-lighting` / `cells` | `crates/horizon-lighting/tests/light_cells_reference.rs` | 7 |
| `horizon-lighting` / `material` | `crates/horizon-lighting/tests/material_reference.rs` | 7 |
| `horizon-particles` / `particles` | `crates/horizon-particles/src/gpu.rs` (`--lib --features graphics`) | 1 |
| `horizon-physics2d` / `physics` | `crates/horizon-physics2d/tests/gpu_shared_simulator.rs` (`--features gpu-particles`) | 3 |
| **Total GPU** | | **66** |

## Non-GPU harness `#[ignore]` (28 freeze-2 native + 1 post-freeze native + 2 examples = 31 live)

| Package / file | Count | Exact test name(s) / gate | Evidence / status |
| --- | ---: | --- | --- |
| `horizon-bridge` / `crates/horizon-bridge/tests/csharp_interop.rs` | 8 | `session`, `reconnect`, `bounds`, `a_stalled_editor_does_not_hold_the_game_back` x sync+async (needs C# BridgePeer via `scripts/verify-bridge.ps1`) | **PASS (real):** `manual-next/owner11/verify-bridge-csharp-interop.log` (**8 passed; 0 failed**, 4.47s). |
| `horizon-ui` / `crates/horizon-ui/tests/tooling_transport.rs` | 2 | `native_language_server_lifecycle` (`HORIZON_LSP`, `HORIZON_LSP_FILE`), `native_debug_adapter_lifecycle` (`HORIZON_DAP`, `HORIZON_DEBUGGEE`) | **PASS (real, opt-in):** `target/transport-verification/lsp-out2.log` (8.38s, `csharp-ls`) & `native_debug_adapter_lifecycle.log` (0.28s, `netcoredbg`). DAP asserts launch/stop/dispose only (no breakpoints/stepping/vars). |
| `horizon-ui` / `crates/horizon-ui/tests/terminal_transport.rs` | 2 | `native_shell_reports_last_output_and_exit`, `profile_lifecycle_is_explicit_and_reports_the_exit` (real local Windows shell) | **PASS (real, 2/2):** `gallery-evidence/editor-terminal-shell1.log` (**2 passed; 0 failed; 6 filtered out**, 0.35s). No Unix PTY. |
| `horizon-audio` / `crates/horizon-audio/tests/audio_workflows.rs` | 1 | `device_opens_pauses_and_stops_with_nothing_to_hear` (`--features device`, silence only) | **PASS (real, silent):** [`audio-verification.md`](audio-verification.md) (48 kHz / 2 ch, zero PCM). |
| `horizon` / `tests/audio_workflows.rs` | 1 | `device_opens_pauses_and_stops_with_nothing_to_hear` (root crate device-gated silent output) | **UNCONFIRMED separate log** — run explicitly if root audio-hook coverage is needed. |
| `horizon` / `examples/editor_tools.rs` | 2 | `live::live_language_workflow_with_csharp_ls`, `live::live_debug_workflow_with_netcoredbg` (`HORIZON_LIVE_PROJECT`, `HORIZON_LSP`/`HORIZON_DAP`) | **PASS (real, 2/2):** `editor-live/editor-live-native4.out` (**2 passed; 0 failed**, 14.04s). Earlier transient failures preserved in `editor-live/{live-*,dap,editor-live-native1}.out`. |
| `horizon` / `tests/render_workloads.rs` | 8 | `time_batches_{adjacent_textures,scroll,static}`, `time_compositor_{every_module_changes,idle,one_module_changes}`, `time_editor_{edit,scroll}` (release timing) | **NOT RUN** (measurement-sensitive; quiet window only). |
| `horizon-physics2d` / `crates/horizon-physics2d/src/workloads.rs` | 5 | `body_statistics_are_the_same_in_two_worlds`, `fluid_dense_grid_against_hash`, `fluid_pair_statistics_are_the_same_in_two_groups`, `map_index_against_every_shape`, `static_grid_against_every_static_body` | **NOT RUN** (deterministic workloads; run on purpose). |
| `horizon-tilemap` / `crates/horizon-tilemap/tests/resolve_paths_workload.rs` | 1 | `owned_against_borrowed_resolution_of_the_town` (release timing) | **NOT RUN** (timing-oriented). |
| `horizon` / `tests/native_window_contracts.rs` | **1 (new)** | `owned_window_smoke` (line 171, `#[cfg(target_os = "windows")]`, `HORIZON_WINDOW_SMOKE_DIR` + exclusive desktop mutex) | **NOT IN FREEZE 2** (added after 18:14 SAST). **NOT RUN** in recorded logs here. |
| **Total non-GPU** | **31 live** (`28 + 2` in freeze 2, `+1` post-freeze) | | |

## Ignored doctests (18 exact, separate from harness `#[ignore]`)

Verified verbatim against `native-frozen-20261220-180647/logs/all.stdout.log` L3862–L3998 and source `/// ```ignore` / `//! ```ignore` scan (23 doc-test harnesses total: 4 passed, 0 failed, 18 ignored in both `all` and `default`; `examples` runs 0 doctests):

| Crate | Count | Source locations |
| --- | ---: | --- |
| `horizon` | 8 | `src/assets2d.rs:19`, `src/assets2d/registry.rs:88`, `src/components2d.rs:6`, `src/loading/ext.rs:12`, `src/loading/ext.rs:62`, `src/loading/plan.rs:184`, `src/loading/screen.rs:44`, `src/loading/service.rs:107` |
| `horizon-bridge` | 1 | `crates/horizon-bridge/src/client.rs:66` |
| `horizon-core` | 1 | `crates/horizon-core/src/diagnostics.rs:74` |
| `horizon-tooling` | 2 | `crates/horizon-tooling/src/debug_session.rs:15`, `crates/horizon-tooling/src/lsp_client.rs:13` |
| `horizon-ui` | 6 | `crates/horizon-ui/src/draw_list.rs:6`, `crates/horizon-ui/src/layout_script/scripted.rs:184`, `crates/horizon-ui/src/prelude.rs:3`, `crates/horizon-ui/src/settings/terminal_features.rs:46`, `crates/horizon-ui/src/skin/applier.rs:11`, `crates/horizon-ui/src/tooling.rs:4` |
| **Total** | **18** | Compile-only documentation snippets not exercised by `cargo test` |

## Conditional custom harness: `host_lifecycle`

- Declared in `Cargo.toml:118-121`: `[[test]] name = "host_lifecycle"`, `harness = false`, `required-features = ["editor"]`.
- `tests/host_lifecycle.rs:1-9`: prints `SKIPPED host_lifecycle (requires Windows and HORIZON_HOST_LIFECYCLE_DIR)` when unset (no libtest summary; excluded from the 157 harnesses and all counts above). `mod language` is further gated on `#[cfg(feature = "assets")]`.
- Latest live matrix (`host-lifecycle/matrix-20261220-181730-731`, [`native-host.md`](native-host.md)): **Vulkan PASS** and **DX12 PASS** (`RTX 3060`, `DiscreteGpu`, 4 frames / 2 redocks / 4 recovery captures). **GL** ran and returned normally on all 3 scenarios, **Unverified** at hardware-type check (`wgpu-hal 31.0.1` GLES reports `type=Other`).

## Feature / target / environment gating (distinct from `#[ignore]`)

- `horizon-audio`: `default = []`; `audio_workflows` requires `--features scene`; device test requires `--features device` + `#[ignore]`.
- Root `horizon` `default = ["gameplay", "assets", "tools", "audio", "editor", "effects", "gamepad"]` (`Cargo.toml:52`).
- WASM checks (`--target wasm32-unknown-unknown`) are compile/type-check surface only; 3 examples (`dock_workspace`, `document_tabs`, `surface_probe`) stay outside the default browser set unless `-WasmExamples all`.
- `allocation-counts` feature is native-only (3 skipped probes in browser `checks-report.json`).
- Mobile launcher crates (`mobile/android/`, `mobile/ios/`) are standalone workspaces outside root `Cargo.toml` and require Android NDK / Xcode SDKs (unavailable on this Windows host).

## Priority list: genuinely unexecuted / needs fresh run

Use per-process env:

```powershell
$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'; $env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"
```

1. **Fresh full freeze (post-18:14 tree, includes new `owned_window_smoke` ignore):** `python -u "$env:CARGO_TARGET_DIR\draft-a0\followup.py"`
2. **Clean single-run full GPU matrix on final source (GPU mutex, serialized):** `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1 -Gpu -Backends vulkan,dx12 -Jobs 3 -KeepGoing`
3. **New `owned_window_smoke` opt-in (isolated Windows profile + desktop mutex):** `$env:HORIZON_WINDOW_SMOKE_DIR='<isolated-dir>'; cargo test --locked -p horizon --test native_window_contracts -- --ignored --exact owned_window_smoke --nocapture --test-threads=1`
4. **Root `tests/audio_workflows.rs` device test (silence only, separate from `horizon-audio` crate):** `cargo test --locked -p horizon --test audio_workflows -- --ignored --exact device_opens_pauses_and_stops_with_nothing_to_hear --nocapture --test-threads=1`
5. **Physics deterministic workloads (release, on purpose):** `cargo test --locked -p horizon-physics2d --release --lib -- --ignored --nocapture body_statistics_are_the_same_in_two_worlds fluid_dense_grid_against_hash fluid_pair_statistics_are_the_same_in_two_groups map_index_against_every_shape static_grid_against_every_static_body --test-threads=1`
6. **Tilemap resolve-path workload (release timing):** `cargo test --locked -p horizon-tilemap --release --test resolve_paths_workload -- --ignored --nocapture --test-threads=1`
7. **Render/timing workloads (8 cases, release, quiet window only):** `cargo test --locked -p horizon --release --test render_workloads -- --ignored --nocapture --test-threads=1`

## Not applicable / excluded

- Hex, 3D, ray tracing, upscaler vendor SDKs, and browser WebGPU runtime execution (tracked separately in [`web-verification.md`](web-verification.md)).
- Any claim of pass without a real log/ledger entry is intentionally omitted.
