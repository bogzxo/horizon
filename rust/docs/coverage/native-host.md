# Native Windows host verification

## Isolated matrix, 20 December 2026

Run from the Rust workspace in an interactive Windows session. The opt-in host refuses to launch outside an isolated working directory and profile. The default host_lifecycle test without its opt-in still prints SKIPPED. The runner builds the real probe and test, obtains executable paths from Cargo artifact messages and uses separate profiles under the C target. Each process gets fresh user, local, roaming, temporary and XDG paths. The runner serializes live children with the Local\HorizonPhase1LiveDesktop mutex. It allows 90 seconds for the mutex and 50 seconds per child. The harness has an additional 35-second watchdog. No OS input injection, driver reset or settings change is needed.

~~~powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\HorizonNativePhase1"
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
.\scripts\verify-host.ps1 -CheckWasm -Adapter 'NVIDIA GeForce RTX 3060'
~~~

The native build and wasm32-unknown-unknown source check both exited 0. The three scenarios each returned normally on all three backends. The strict matrix process exited 1 because GL did not report a verifiable hardware type.

| Actual Horizon diagnostics | Surface | Lifecycle | Recovery | Hardware verdict |
| --- | --- | --- | --- | --- |
| NVIDIA GeForce RTX 3060, Vulkan, DiscreteGpu | 4 frames | 2 redocks | 4 captures | Pass |
| NVIDIA GeForce RTX 3060, Dx12, DiscreteGpu | 4 frames | 2 redocks | 4 captures | Pass |
| NVIDIA GeForce RTX 3060/PCIe/SSE2, Gl, Other | 4 frames | 2 redocks | 4 captures | Unverified |

The GL behavior comes from individual process reports. The runner rejected all three GL cases at the identity check. The installed wgpu-hal 31.0.1 GLES adapter classification in src/gles/adapter.rs lines 143–161 uses Other for devices it cannot classify. No hardware status was inferred from the name. The earlier matrix-20261220-181705-817 attempt stopped after the build when PowerShell did not return a child exit code. The runner now uses ProcessStartInfo with separate output streams.

Each lifecycle report shows a 640 by 420 primary, the programmatic popout and a later tab drag outside, editor edits, bounds and focus events on each cycle, retained French then English labels with one repaint per switch, restored selection and focus, and a decoded nonuniform screenshot after restore. The input events go through Horizon inside the test process. The reports establish a worker wake and restore command. Independent OS observation of the minimized state was outside this pass.

The recovery scene draws a white marker only until SubmittedFrame2D first reports the current generation. Both windows checked it on both generations alongside the red asset and blue then green UI. A late capture of a subsequent frame would miss the marker. The primary and secondary shared an initial device ID and a distinct replacement ID. Both captures queued before the failed presentation arrived after replacement. Frame IDs in report.txt identify the observed submission when each callback was consumed. The marker independently checks the captured frame. Programmatic secondary closure preceded normal primary return.

Evidence is under C:\Users\bogdan\AppData\Local\HorizonNativePhase1\host-lifecycle\matrix-20261220-181730-731. See results.txt, build and wasm logs, then each backend-scenario directory for out.log and err.log. Lifecycle directories also contain report.txt, layout data and restored.png. Recovery directories contain report.txt and window-{0,1}-{0,1}.png. The controlled request exercises application device replacement only. Browser recovery, driver faults and live physical HDR behavior remain outside this evidence.

## Earlier evidence

## Surface probe

On 2026-12-20 the existing hidden 320 × 200 probe selected the NVIDIA GeForce RTX 3060 on each requested backend. Vulkan, Dx12 and Gl each reported four frames recorded and process exit 0. The OpenGL adapter string included PCIe/SSE2. Logs are in `%LOCALAPPDATA%\HorizonNativePhase1\host-lifecycle` under `verified-*.txt`, `verified-*.err` and `probe-results.txt`. These runs check initialization and bounded drawing. They do not establish presented pixel correctness or input handling.

## Lifecycle workload

The workload exercises the same public DockHost, CodeEditor, SecondaryWindowQueue and PopoutRunner paths as dock_workspace. It opens the editor pane programmatically and queues an edit against the live secondary UI. After closing the secondary it requires the original widget ID to resolve to the edited document in the restored pane. The test then requests an application wake from a worker, minimizes the primary, sends a delayed restore command, decodes a fresh screenshot and checks the primary close callback. A 35-second watchdog records a failure and terminates a stalled process. No pointer drag, keyboard input, clipboard access or saved workspace is required.

## First single-cycle runs on 2026-12-20

The first Vulkan run reached the secondary window and failed with wgpu validation in `Surface::configure` (invalid surface, exit 101). The host had registered the primary device alone and the registry created an unrelated wgpu instance. The host now gives the registry the same instance and device and reattaches existing windows after device replacement. Device loss itself was not induced. A separate control-flow issue prevented queued restore commands from being drained while hidden drawing was idle. Desktop command nudges now drain the queue on the host thread while hidden and not suspended.

The scoped build used `cargo test -p horizon --test host_lifecycle --no-run --message-format short`. The resulting executable ran directly with each backend and a fresh output directory. A separate read-only Win32 observer enumerated only the child process's main-thread windows, checked process ownership, and recorded foreground, client area and iconic state in `windows.log`. This observer was used for the runs below and is external to the Rust harness. The harness records focus and bounds notifications but leaves foreground and iconic state verification to the observer.

| Backend | Evidence folder under host-lifecycle | Result |
| --- | --- | --- |
| Vulkan | `fixed` | Exit 0 |
| Direct3D 12 | `fixed-dx12` | Exit 0 |
| OpenGL | `fixed-gl` | Exit 0 |

All three runs observed the primary change from 520 × 360 to 640 × 420, the secondary become foreground and resize from 540 × 380 to 448 × 316, then a programmatic secondary close and successful redock. The editor still contained the exact text `edited in secondary`. After the worker wake, the primary was observed iconic with a zero client area, then restored to 640 × 420. Each run decoded a nonuniform `restored.png`, accepted the primary close and returned from the host. See `report.txt`, `windows.log` and `stderr.log` in each evidence folder. The initial failure remains in `initial`.

These observations cover an application update following a worker wake, without measuring idle CPU or proving that no other event could have woken the loop. The harness uses the public tear-off command and a programmatic close, so pointer drag, caption-button handling and manual docking targets remain unverified. The Vulkan capture shows a narrow restored tab group beside the empty center slot, with text clipped by the editor viewport. Document state was verified independently of the capture. Exact split geometry and cross-backend pixel equality were not asserted.

## Repeated redocking and layout restoration

The initial two-pane setup follows the tree and editor placements in `examples/dock_workspace.rs`. With a reserved empty center slot and the tree docked left at 0.24, docking the editor to Center without a target adds it to the first ordinary tab group. See `Horizon.UI/Components/Docking/DockWorkspace.cs` in `DockPaneTo` and Rust `horizon-docking/src/lib.rs` in `dock_pane_to`. The empty center slot remains separate. The C# visibility regression in `Horizon.Tests/UI/DockWorkspaceTests.cs` requires the previous split size to survive hiding and showing a pane.

The extended workload compares the complete split tree, tab order, selected editor and arranged body before and after two redocks. It feeds mouse move, down, drag and up events through the live primary UI's normal input and capture path. The first tear-off uses the command API. After a divider drag, the test shrinks the client area, expands it again, loads both JSON snapshots without changing the window size and drags the editor tab outside the workspace. The script is confined to the harness UI and does not exercise Windows mouse delivery or cross-monitor DPI transitions.

### Extended Vulkan run

On 2026-12-20 the RTX 3060 Vulkan run exited 0 with a scale factor of 1.0 (96 DPI). The primary window started at 520 × 360. Both popouts reported focus and the requested 448 × 316 secondary bounds. Each close returned its edited document to the original widget. The root retained the horizontal split with tabs `tree`, `editor` on the left, `editor` selected and a reserved center slot on the right.

| Operation | Primary client | Editor body in logical pixels |
| --- | --- | --- |
| Initial arrangement and first redock | 640 × 420 | 152.64 × 392 |
| Pointer drag of divider | 640 × 420 | 407.60 × 392 |
| Shrink | 520 × 360 | 330.69 × 332 |
| Expand | 640 × 420 | 407.60 × 392 |
| Load narrow JSON | 640 × 420 | 152.64 × 392 |
| Load expanded JSON | 640 × 420 | 407.60 × 392 |
| Drag editor tab outside, edit and redock | 640 × 420 | 407.60 × 392 |

The initial width equals 24% of the 636 logical pixels remaining after the four-pixel divider. The first screenshot's clipping follows that initial placement. Neither redock lost width. The final screenshot shows the complete line `edited in secondary`. The dock owner's updated drag-out handling and layout invalidation were present during the run. No host adjustment was needed for this geometry.

Evidence is in `%LOCALAPPDATA%\HorizonNativePhase1\host-lifecycle\layout` as `report.txt`, `narrow.json`, `expanded.json`, `restored.png` and standard output and error logs. The scoped build used the same no-run command as above. The compiled executable ran with `WGPU_BACKEND=vulkan` and that fresh directory under the shared desktop mutex. The expanded case was run on Vulkan only.

## Controlled device replacement

Set `HORIZON_HOST_RECOVERY=1` alongside a fresh `HORIZON_HOST_LIFECYCLE_DIR` to select the separate two-window scenario in `tests/host_lifecycle/recovery.rs`. Compile using the no-run command above. Run the resulting executable in its own directory under the shared desktop mutex. Leave the recovery variable unset for the editor and localization workflow.

The native host installs a `DeviceRecovery` resource on the primary engine. A clone can be passed to a secondary scene. Calling `request_replacement()` marks the current device generation for replacement at presentation and wakes the primary event loop. Duplicate and retired requests return false. Reacquire the resource after recovery. This operation does not destroy the device or request an OS reset. The host creates a new graphics device, pipelines and surfaces while preserving the windows and scenes. Secondary presenters now observe the same loss signal as the host for that device. A secondary that reaches presentation first waits for reattachment. Reattachment releases its old swap chain before binding the replacement to the same native window.

The scenario queues a capture on each old presenter after requesting replacement and before its failed presentation. The expected capture is the next successful submission. A blue UI marker before replacement becomes green on the new device. The original red world image must remain visible in both windows. The harness checks both markers, submission IDs, device identities, extent, world and UI draw counts, retained loss reason, and programmatic closure. This exercises pending captures. It does not inject faults into GPU reads already in flight or establish recovery from a driver crash.

### Windows evidence, 2026-12-20

The scoped executable exited successfully in three fresh processes with `WGPU_BACKEND` set to `vulkan`, `dx12` and `gl`. These are requested backend settings. The recovery harness did not log adapter names. In each run both windows reported the same new device ID, distinct from their original shared device. Both retained the original loss ID and reason. Submission IDs advanced, output remained 480 ? 320 and 320 ? 240, and each sampled submission reported one world draw and one UI draw. Each readback contained the original red image and the expected blue or green UI half. Both queued captures completed on the replacement generation. The primary returned normally after the secondary closed.

Logs under `%LOCALAPPDATA%\HorizonNativePhase1\host-lifecycle` include `recover-build.log` and the directories `recover`, `recover-dx12` and `recover-gl`. Each contains `report.txt`, `windows.log` and four PNGs named `window-{window}-{generation}.png`. Window 0 is the primary and generation 0 is the original device. The observer recorded only the test process's own windows. No OS reset, device destruction, driver fault or browser device loss was induced.


## Surface loss after successful startup

The 20 December recovery change follows Horizon/Graphics/Vulkan/SurfaceLifecycle.cs and Graphics/Device/GraphicsDevice.Surface.cs. It supersedes the immediate one-shot Lost description in graphics-menu-presentation.md. Each Presenter owns a SurfaceRecovery snapshot available through surface_recovery() and the engine resources. SurfaceStatus describes attached versus explicitly detached intent and device loss. Check SurfaceRecovery.pending separately for an unavailable attached surface. losses counts distinct incidents and failures counts unsuccessful replacements. last_error retains the most recent failed replacement on that presenter even after a later success. A new presenter starts fresh.

- Startup creates a window surface and requests a compatible high-performance adapter. This is a preference, not a hardware guarantee. Initial surface, adapter, device and configuration failures propagate. HORIZON_GPU_DIAGNOSTICS=1 requests optional diagnostics. It does not force a backend or grant hardware verification.
- Successful and suboptimal acquisitions can draw. Timeout and occlusion skip a frame. Outdated reconfigures the current surface and skips. Validation remains an error. The retry branch only covers surface creation and missing presentation support after Lost. It does not catch device errors, panics or out-of-memory callbacks. The wgpu creation error itself is opaque.
- Lost releases the invalid surface and clears color and capture targets. The next drawable frame attempts recreation on the existing adapter. Failure skips exactly 30 further drawable frames before trying again. Each skipped presentation reuses the pacer's refresh deadline. Hidden windows idle. Zero-size and suspended frames do not consume retries. No sleep, busy loop or new device request is introduced. A successful replacement refreshes capabilities and configuration. Explicit detach cancels the pending countdown and keeps the offscreen path. Secondary windows count failed attempts against their existing 600-failure close limit, excluding countdown frames.
- The targeted native command cargo test --locked -p horizon --lib surface_recovery_ passed two tests, with 129 filtered out. See manual-next/platform-recovery.log under the C target. The tests cover two independent state machines, repeated failures, loss deduplication, cancellation, the countdown boundary and hidden/visible deadlines for both pacing modes. The previous live matrix predates this change. Controlled device replacement and reattachment do not prove driver loss recovery. No fault injection or new live run was attempted.
