# Native GPU verification, 2026-12-20

First pass of the named native GPU opt-ins on the real machine. Nothing was changed in production code, tests or scripts.

## Machine and adapter

- Windows 11, `NVIDIA GeForce RTX 3060`, driver `32.0.16.2114`, `Win32_VideoController` status OK. Discrete hardware, no software adapter.
- The canvas test prints its adapter, per backend: `NVIDIA GeForce RTX 3060 on Vulkan` (`gpu-vulkan-canvas.log`) and
  `NVIDIA GeForce RTX 3060 on Dx12` (`gpu-dx12-canvas.log`). `verify.ps1` only asserts the backend name for the canvas suite.
- `HORIZON_GPU_TEST=1` and `WGPU_BACKEND=<backend>` are set by the script around the cargo calls and restored afterwards.

## Command

```
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "& .\scripts\verify.ps1 -Gpu -Backends vulkan,dx12 -LogDir target\verify-gpu\ctarget -Jobs 3 -KeepGoing; exit $LASTEXITCODE"
```

with `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`
(the shared C target the orchestrator assigned when D ran low on space). `--ignored --exact --nocapture --test-threads=1` over the
named allowlist only, never a blanket `--ignored`. This pass used the 35-case allowlist the script had when it started; the script
now lists 60 (25 `adapter_paths` cases added meanwhile), which this pass did not run.

Logs (all under `rust/target/verify-gpu`, ignored by git):

| Path | What |
| --- | --- |
| `verify-gpu-attempt1-file-arg-console.txt` | attempt 1, `-File` with `-Backends vulkan,dx12`, exit 2 (script finding 1) |
| `verify-gpu/gpu-vulkan-{canvas,effects,cells}.log` | attempt 2 on the D target (rust/target), stopped after `cells` when D ran low on space |
| `verify-gpu/gpu-vulkan-material-interrupted-on-D-target.log`, `verify-gpu-run2-console-interrupted.txt` | the build I stopped on request |
| `verify-gpu/ctarget/gpu-{vulkan,dx12}-*.log`, `summary.txt`, `../ctarget-console.txt` | the full pass, 14 steps |

## Result per backend: 35 cases, all 35 executed on each

Distinct test names found in the `test <name> ... ` lines of the logs: 35 on vulkan, 35 on dx12, each with `0 ignored`
and no skip text, so every selected case ran (a skip would have failed the script's judge).

| Suite (cases) | vulkan | dx12 |
| --- | --- | --- |
| canvas (3) | 3 pass | 3 pass |
| effects (11) | 9 pass, 2 fail | 9 pass, 2 fail |
| cells (7) | 5 pass, 2 fail | 5 pass, 2 fail |
| material (6) | 4 pass, 2 fail | 4 pass, 2 fail |
| pipeline (4) | 3 pass, 1 fail | 3 pass, 1 fail |
| particles (1) | 1 pass | 1 pass |
| physics (3) | 3 pass | 3 pass |
| total | 28 pass, 7 fail | 28 pass, 7 fail |

Both backends fail the same seven cases with identical measurements, so none is backend specific:

| Case | Where | Measured |
| --- | --- | --- |
| `bloom_glows_round_bright_pixels_only` | `crates/horizon-graphics/tests/effects_reference.rs:351` | `luma(after at 27,32) > luma(before) + 3.0` failed, no glow beside the dot |
| `a_pane_over_a_pane_sees_the_pane_behind_it` | `effects_reference.rs:558` | `the red pane tints the backdrop` (`seen_red[0] > behind[0] + 20` failed) |
| `ao_is_what_the_c_sharp_pair_says_for_walls_sprites_and_their_receivers` | `crates/horizon-lighting/tests/light_cells_reference.rs:545` | `open floor takes all the ambient`, left 127, right 128 |
| `pixel_size_zero_is_the_per_fragment_path_the_cpu_reference_describes` | `light_cells_reference.rs:391` | pixel 32,32 channel 1: 206 against 233 |
| `shiny_pixels_get_the_highlights_the_cpu_reference_says` | `crates/horizon-lighting/tests/material_reference.rs:501` | pixel 24,32 channel 1: 206 against 254 |
| `the_receiver_comes_from_the_material_green` | `material_reference.rs:622` | pixel 26,32: 88 against 101 |
| `pipeline2d::material_pixels::deferred_material_and_ao_debug_pixels` | `src/pipeline2d.rs:1968` | x=20 expected [216,216,216,255], got [236,236,236,255] |

What the measurements point at (not diagnosed further, no source was changed): the lighting failures are the highlight/shoulder
region (rendered channel is lower than the CPU reference at the bright pixel, 206 against 233 and 254, and the pipeline row is
the other way, 236 against 216); the lighting owner is comparing the C# `deferred.slang` hue-preserving 0.8 shoulder with the
Rust compression over all channels. Bloom and glass are `horizon-graphics` effects, a different crate from the lighting ones. The two effects failures reproduced on the first binaries (D target) and the fresh ones (C target).

Source churn: `cells` passed 7/7 in the first, D-target run (14:02) and failed 2/7 in the C-target run, in which
`crates/horizon-lighting/src/lib.rs` had been modified at 14:19. The earlier run's log is kept in `verify-gpu/gpu-vulkan-cells.log`.
`material` and `pipeline` were not run before that change, so they have no earlier baseline.

## Script and identity changes (second pass)

`scripts/verify.ps1` and `crates/horizon-graphics/src/device.rs` were changed for what the first pass found. Nothing else.

- **Backends as a list:** `-Backends`, `-Package`, `-WasmExamples` and the new `-GpuSuite` split on commas, so `powershell.exe -File … -Backends vulkan,dx12` works (first pass: exit 2).
- **Evidence on the build drive:** the default `-LogDir` is `<CARGO_TARGET_DIR>\verify` when that variable is set. The header prints the log dir and cargo target.
- **Per-case device identity.** `GraphicsDevice::request_with_timestamps` is the only place in the workspace that requests an adapter or device (`crates`, `src`, `tests`, `examples`, `tools` searched), so every GPU helper goes through it. With `HORIZON_GPU_TEST=1`, native only, it prints on stderr, once per device:
  `HORIZON_GPU_DEVICE name="<adapter>" backend=<Backend> type=<DeviceType>`. Without the variable nothing is printed.
  The runner uses only that tag (the older `adapter: …` helper message and the canvas println are ignored, so nothing counts twice).
  With `--nocapture --test-threads=1` libtest starts a case with `test <name> ... ` before its output, so each tag line belongs to the case started last. A case may make several devices; all are checked.
- **The judge fails the step on:** nonzero exit (crash codes print as decimal and hex, for example `0xc0000005`), timeout, skip or no-adapter text, an allowlisted case that never started or has no device line, a count other than `N passed; 0 failed; 0 ignored`, a device line on another backend, any type other than `DiscreteGpu` or `IntegratedGpu` (so `Cpu`, `VirtualGpu`, `Other` fail), a device line before any test started. `-AllowUnverifiedBackend` accepts only the missing-device-line case. Nothing retries. `HORIZON_GPU_ALLOW_SOFTWARE` is removed for the run.
- **Inventory audit:** unchanged in meaning (an `#[ignore]` GPU test that is not in the allowlist fails the run as `gpu-inventory`), but it audits every suite of the selected packages even when `-GpuSuite` selects fewer. My first filtered run mis-reported `effects_reference` cases as unlisted until that was fixed.

### Controls (synthetic logs, no cargo; `Test-GpuLog` with backend `vulkan`, cases `a_case`, `b_case`)

12 of 12 behaved as expected: good (one device in `a`, two in `b`) passes; wrong backend in `b`, a `Cpu` second device, no device line for `b`, helper-only `adapter:` lines, both lines under `a` and none under `b` (a global count would pass this), `b` never started, skip text, exit `-1073741819`, timeout, a failed test (exit 101), and a device line before any test all fail with the reason named. With `-AllowUnverifiedBackend` the missing line passes.

### Real scoped runs (shared C target, `-GpuSuite`, 3 jobs, no full matrix)

| Run | Result |
| --- | --- |
| vulkan canvas | pass, 3 devices over 3 cases, `NVIDIA GeForce RTX 3060 on Vulkan` |
| vulkan particles | pass, 1 device over 1 case |
| vulkan physics | pass, 4 devices over 3 cases (one case made two) |
| dx12 canvas, particles, physics | pass, `NVIDIA GeForce RTX 3060 on Dx12`, 3 / 1 / 4 devices |

Logs: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\verify-gpu-identity` and `verify-gpu-identity2`.
The first of those runs also reported `gpu-inventory` as failed: that was the filter bug above. The second (after the fix) reports a real one:
`crates/horizon-lighting/tests/material_reference.rs::dark_colours_are_not_compressed_and_bright_ones_keep_their_hue`
is an `#[ignore = "requires a WebGPU adapter"]` case not in the allowlist (added by the lighting owner meanwhile). The script fails on it by design until it is listed.

The full matrix is not rerun in this pass (effects and lighting were still being fixed); the first-pass failures above are not re-measured here.

## Inventory and launch (current)

The allowlist is now **66 cases per backend** (first pass: 35; later 65; now 66):

| Suite | Cases | Source |
| --- | --- | --- |
| canvas | 3 | `horizon-graphics/tests/gpu.rs` |
| effects | 11 | `horizon-graphics/tests/effects_reference.rs` |
| device-readback | 1 (`device::tests::gpu::gpu_device_formats_and_readback`) | `horizon-graphics/src/device/tests.rs` (`--lib`) |
| cells | 7 | `horizon-lighting/tests/light_cells_reference.rs` |
| material | 7 (6 + `dark_colours_are_not_compressed_and_bright_ones_keep_their_hue`) | `horizon-lighting/tests/material_reference.rs` |
| adapter-paths | 28 (25 listed by the script owner + the 3 `srgb::` cases of `tests/adapter_paths/srgb.rs`) | `tests/adapter_paths/*.rs` |
| scale-reference | 1 (`spatial_offscreen_readback`, ignored hardware case) | `tests/scale_reference.rs` |
| pipeline | 4 | `src/pipeline2d.rs` |
| particles | 1 | `horizon-particles/src/gpu.rs` |
| physics | 3 | `horizon-physics2d/tests/gpu_shared_simulator.rs` |

The `adapter_paths` count is 28, not 25: `srgb.rs` was added to the test target after the 25 were listed, and the old inventory audit,
which only looked at the packages of the selected suites, would have reported them only as unlisted.

`Test-GpuInventory` now runs at the start of every `-Gpu` run, over the whole workspace and the full allowlist, whatever `-Package`
or `-GpuSuite` select. A GPU opt-in is an `#[ignore = "<reason>"]` whose reason says GPU or WebGPU (or names `HORIZON_GPU_TEST`) in front of a
`fn`, in `src`, `tests`, `examples` or `benches` of the root package and of every crate. Other ignores (audio output, C# interop, timing
workloads, and the debug-adapter test whose reason says "stdio adapter") are not GPU opt-ins and are left alone. The run fails as
`gpu-inventory` when:

- a declared opt-in is not in the allowlist (a new test),
- a listed case is no longer declared (removed or renamed),
- the same function name is declared twice in one package (the allowlist could not tell them apart),
- a case is listed twice.

Result on the current tree: `66 declared GPU opt-ins = 66 listed`, checked read-only against the sources. Controls (drop one listed case, list a made-up one, and synthetic GPU logs for the new case) report both directions. The audit never passes discovered names to cargo.

### Scale-reference case and controls (third pass)

`tests/scale_reference.rs::spatial_offscreen_readback` is a new `#[ignore = "requires HORIZON_GPU_TEST=1 and a real graphics adapter"]`
hardware case. It uses `tests/adapter_paths/support.rs::gpu()`, so it requires `HORIZON_GPU_TEST=1`, refuses software adapters
(`HORIZON_GPU_ALLOW_SOFTWARE` is removed by the runner), and goes through `GraphicsDevice` so it prints the normal per-device
`HORIZON_GPU_DEVICE` identity tag. The allowlist lists it as the `scale-reference` suite (`-p horizon --test scale_reference`) on
both backends; the judge therefore requires `test spatial_offscreen_readback ... ` and at least one device tag for that case,
with backend `Vulkan` or `Dx12` matching the run and a hardware device type.

Read-only scripted controls (no cargo, no GPU launch) passed:

- inventory positive: `65 declared GPU opt-ins = 65 listed`;
- inventory negative, missing test: dropping `spatial_offscreen_readback` reports
  `not in the allowlist: horizon/spatial_offscreen_readback in tests\scale_reference.rs`;
- inventory negative, wrong/renamed test: adding `spatial_offscreen_readback_renamed` reports
  `not in the allowlist: horizon/spatial_offscreen_readback in tests\scale_reference.rs` and
  `listed but no longer declared: horizon/spatial_offscreen_readback_renamed`;
- `Test-GpuLog` positive: a synthetic `spatial_offscreen_readback` log with one Vulkan hardware device line passes;
- `Test-GpuLog` negatives: missing `test spatial_offscreen_readback ...` line, wrong backend device line, missing device line,
  device line before any test, and a second `Cpu` device all fail with the reason named; `-AllowUnverifiedBackend` was not used.

No GPU test or full matrix was run in this pass (it waits for the lighting and scaler owners' coordinated signal). The matrix
command below is the next step once that signal is given.

### How to launch the full matrix (no fallbacks)

```
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'; $env:CARGO_INCREMENTAL = '0'; $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1 -Gpu -Backends vulkan,dx12 -Jobs 3 -KeepGoing
```

Logs go to `<CARGO_TARGET_DIR>\verify` (on C). Do not pass `-AllowUnverifiedBackend` (it only accepts a case with no device line), `-GpuSuite` or `-Package`
(they run fewer cases). A complete run is 2 backends x 10 suites = 20 steps plus `gpu-inventory`, 132 case executions, and exit 0 only if every one is verified.
`-KeepGoing` keeps going after a failed step so the matrix is complete; a crash or timeout still fails its step and nothing is retried.
Run it on a quiet machine, the suites are slow to compile on a cold target and the pipeline and particles steps took 4 to 8 minutes each when others were building.

## First-pass script findings, status

1. `-File` with a comma list: fixed (see above).
2. Backend identity only checked for canvas: replaced by the per-case device line.
3. Count check does not check names: names are now checked per case (`never started`).
4. Decimal-comma timings: unchanged, cosmetic.
5. A cold target makes the first step slow: unchanged (a canvas step took 282 to 481 s while others were also building).

## 2026-12-20 inventory update (no GPU run)

- Added missing hardware readback case to allowlist: `horizon-graphics --lib` `device::tests::gpu::gpu_device_formats_and_readback` (`crates/horizon-graphics/src/device/tests.rs`, `#[ignore = "requires a WebGPU adapter"]`) as suite `device-readback`.
- Updated `scripts/verify.ps1` `-GpuSuite` help/list and suite table; no check weakened (same per-case device-tag/backend/hardware/skip/missing-name/count rules).
- Bounded checks only (no build, no tests, no GPU): PowerShell AST parse of `scripts/verify.ps1` = 0 errors; inventory scan = `66 declared GPU opt-ins = 66 listed`, 0 problems. Negative in-memory controls: dropped case -> "not in the allowlist: horizon-graphics/gpu_device_formats_and_readback"; renamed case -> "not in the allowlist..." + "listed but no longer declared..."; duplicate -> "listed twice...".

## 2026-12-20 full matrix run (authorized)

- Invocation (PowerShell 5.1-safe): `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1 -Gpu -Backends vulkan,dx12 -Jobs 3 -KeepGoing -LogDir <unique C subdir>` under per-process `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`, `%USERPROFILE%\.cargo\bin` on PATH. Serialized with named mutex `Local\HorizonPhase1LiveDesktop` (acquired before run, released in finally; abandoned treated as acquired). No `-AllowUnverifiedBackend`, no retries, no CPU/virtual substitute.
- Log dir: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\verify-gpu-matrix-20261220-164418` (`summary.txt` + per-step logs). Prior logs retained.
- Env: `cargo 1.100.1 (3acc79c0c 2026-11-05)`, Windows host, adapter reported by device tag: `NVIDIA GeForce RTX 3060` (Vulkan / Dx12 as selected).
- Inventory: `PASS gpu-inventory - 66 declared GPU opt-ins = 66 listed`.

| Step | Result | Cases | Device identity / note |
| --- | --- | --- | --- |
| gpu-vulkan-canvas | PASS | 3/0/0 | 3 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-effects | PASS | 11/0/0 | 11 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-device-readback | PASS | 1/0/0 | 1 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-cells | PASS | 7/0/0 | 7 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-material | PASS | 7/0/0 | 7 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-adapter-paths | PASS | 28/0/0 | 28 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-scale-reference | PASS | 1/0/0 | 1 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-pipeline | PASS | 4/0/0 | 4 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-particles | PASS | 1/0/0 | 1 device(s), NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-vulkan-physics | PASS | 3/0/0 | 4 device(s) over 3 cases, NVIDIA GeForce RTX 3060 on Vulkan |
| gpu-dx12-canvas | PASS | 3/0/0 | 3 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-effects | PASS | 11/0/0 | 11 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-device-readback | PASS | 1/0/0 | 1 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-cells | PASS | 7/0/0 | 7 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-material | PASS | 7/0/0 | 7 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-adapter-paths | FAIL (compile) | 0 executed / 28 expected | exit 101; `horizon-ui` compile errors; no device lines; never started (not a GPU/test failure) |
| gpu-dx12-scale-reference | FAIL (compile) | 0 executed / 1 expected | exit 101; `horizon-ui` compile errors; no device lines; never started |
| gpu-dx12-pipeline | FAIL (compile) | 0 executed / 4 expected | exit 101; `horizon-ui` compile errors; no device lines; never started |
| gpu-dx12-particles | PASS | 1/0/0 | 1 device(s), NVIDIA GeForce RTX 3060 on Dx12 |
| gpu-dx12-physics | PASS | 3/0/0 | 4 device(s) over 3 cases, NVIDIA GeForce RTX 3060 on Dx12 |

- Totals: Vulkan 66/66 passed (0 failed, 0 ignored), all with real hardware device tags on selected backend. DX12 33/33 executed passed (0 failed, 0 ignored), 33 not executed due compile blocker (adapter-paths 28 + scale-reference 1 + pipeline 4). No skips, no wrong-backend/software-adapter/device-loss reports.
- Blocker (owner: horizon-ui): `crates/horizon-ui/src/dock_widget.rs` compile errors (`error[E0424]: cannot find value \`self\` in this scope`, lines 2056/2111/2126) prevented DX12 adapter-paths/scale-reference/pipeline from building/running. Same suites passed on Vulkan in this run. No harness/test/engine/production code changed.

## 2026-12-20 DX12 split retry (authorized, after UI compile fix)

- Not a clean single-run full matrix. Split run only for the 3 DX12 suites not executed in the previous matrix due the horizon-ui compile blocker.
- Invocation: `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1 -Gpu -Backends dx12 -GpuSuite adapter-paths,scale-reference,pipeline -Jobs 3 -KeepGoing -LogDir <unique C subdir>` (same C target/env/mutex discipline; mutex held for run).
- Log dir: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\verify-gpu-dx12-retry-20261220-170815` (`summary.txt` + per-step logs).
- Inventory: `PASS gpu-inventory - 66 declared GPU opt-ins = 66 listed`.
- Results (NVIDIA GeForce RTX 3060 on Dx12, real device tags): `gpu-dx12-adapter-paths` PASS 28/0/0 (28 device(s)); `gpu-dx12-scale-reference` PASS 1/0/0 (1 device(s)); `gpu-dx12-pipeline` PASS 4/0/0 (4 device(s)). Exit code 0.
- Aggregate status (split): Vulkan 66/66 PASS from `verify-gpu-matrix-20261220-164418`; DX12 33/33 PASS from same matrix + 33/33 PASS from this retry = 66/66 DX12 cases passed across split runs. No failures, no skips, no wrong-backend/software-adapter/unverified cases. Clean single-run DX12/Vulkan full matrix still not claimed until reverified on final source.

## Limits

- Native desktop only: no WebGPU, no browser, no mobile, no CPU suite, no timing comparison.
- The 25 `adapter_paths` cases, the new lighting case and the new scale-reference case are not in the first-pass numbers.
- The run overlapped other agents' builds and a reserved measurement window (14:36 to 14:39); no timing was measured here.
