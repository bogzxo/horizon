# Phase 1 browser verification

On 2026-12-20 the Windows host ran headless Microsoft Edge 159.0.4402.72 through Playwright with a hardware NVIDIA Ampere WebGPU adapter. The T3 preview browser returned no adapter. Each route used its own isolated browser context on loopback. The harness records successful canvas texture acquisitions, dimensions, browser events, resource status, console warnings, page errors and uncaptured device errors. Acquiring a texture alone does not establish rendering correctness. The JSON and screenshots below are local artifacts under `target/web-evidence/`. No performance conclusions follow from this run.

## Initial package

With Cargo on PATH, two build jobs, incremental compilation disabled and dev debug info disabled, `powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 -All` built and verified all ten entries in `web/examples.csv` (`package.log`). The first canvas visit requested a missing favicon. The entry page now declares an empty data icon. After restaging the HTML, all ten examples acquired WebGPU textures with canvas focus and no uncaptured device or browser errors (`verified/<example>.json` and PNG). The gallery reached running state. Edge warned about the deprecated ScriptProcessorNode and ignored Windows adapter power preference.

The canvas sample resized to 960?640, released and regained focus, handled keyboard, pointer and wheel input and loaded brush.txt over HTTP. An in-memory DataTransfer file changed the displayed brush scale to 1.77?. This did not exercise OS file dragging. The desktop screenshot in `desktop-baseline/` showed the typed Browser workflow task and the completed background job, but a dark clear obscured the light theme heading.

The seeded gallery queue (`verified/checks-report.json`, seed 24301) failed with 441 of 551 assertions passing, 110 failing and three separate skips. Of the failures, 46 arose from lack of copy usage on the BGRA surface across CRT resolution, scale quality, render scale, surface and pipeline checks. The others affected controls, layout, navigation, skins, modal text editing, tilemap and physics. The standalone layout case passed 23 of 38. Failed captures prevented dependent pixel assertions from running, so denominators can change after fixes.

## First portable readback run

The `capture-c/checks-report.json` run recorded 929 passed, 165 failed and three skipped assertions. It includes each passing assertion name as well as failures and skips. No unsupported readback or uncaptured GPU errors occurred. Each surface stage now returned an image, but every stage failed both colour checks. All five graphics cases together had 117 failures. In `Frame::transformed` the temporary world canvas was dropped after drawing. The engine owner restored it to the frame. This run predates that correction.

Listing the embedded skin assets by directory exposed the theme files to the loader. All 268 skin assertions passed. The remaining 48 failures were in UI parts (23), layout (15), navigation (9) and physics (1). Tilemap, particles, text, basic UI and controls completed without skips or failures. The two UI parts allocation probes and an Apple check were explicitly skipped.

The desktop list now takes the available vertical stack space. The text field can contract to keep both buttons in bounds, and the browser clears to the active theme background. The `boots-c/hello_desktop_app` screenshots at 960?640, 640?480 and restored 1280?800 retain the entered task, completed job and status bar. The narrow screenshot includes the entire job button.

## Camera and gameplay runs

After the engine restored transformed canvases, `world-c/checks-report.json` recorded 1037 of 1094 passing and 57 failures. Surface (57/57), pipeline (45/45) and layout (38/38) cleared. The new package built all ten entries (`all-c.log`). The nine non-gallery examples in `boots-c/` and the gallery in `world-c/` all acquired hardware WebGPU surfaces without browser or uncaptured device errors. With the shared C drive native target, `cargo test -p horizon --example hello_desktop_app --color never` passed all 13 tests (`desktop-native-c.log`).

The first camera correction used the configured view for world transforms and light bounds. A zero-time update did not publish that view. Compare `probe-c/check-render-scale-quality-scene.png` with `camera-c/check-render-scale-quality-scene.png`. The latter centres the cellar but still shows very dark tiles. The `camera-c/checks-report.json` run passed 1076 of 1097, with 21 graphics failures and three native allocation skips. All UI assertions that ran succeeded.

The reference `PhysicsCheck.cs` initializes peak height to zero in an entirely negative-Y jump, then compares it against spawn height ?290 plus 60% of ballistic height. The grounded launch is ?300. With speed 215 and gravity 1200, even ideal flight cannot clear the resulting ?278.44 target. The zero initial value makes the reference peak comparison vacuous. The port independently checks grounded wall contact, records launch Y, and measures a real peak, upward travel with a jump event, airborne descent and grounded return. At 120 Hz the two stages each have a 240-step limit. Stationary motion yields zero rise and cannot satisfy the positive ascent, 11.56-unit minimum rise or descent conditions. In `camera-c/check-physics-report.json` all 20 assertions passed with measured rise 18.38 against ideal 19.26.

## Isolating the cellar

The fixture now also synchronizes the camera resource used for tile culling. In `culling-c/` the unlit sample still showed a mean red value of 16.73 near the centre and 5.02 when lit. The clear colour plus the surviving blob could mimic a textured frame. The tile renderer converted world minimum Y directly to the first Tiled row, reversing the visible range in a Y-up scene. The tilemap owner ordered the endpoints. The gallery independently measures horizontal variation on brickwork clear of the sprite, label and lamp glow, checks the unlit map, and compares lighting against that control. The upper-left text band, two-axis luma gradient and brightness of the world below the UI follow `RenderScaleQualityCheck.cs`. The CRT also uses the reference full-width rows from 15% to 90% of the image height with a minimum mean luma of 0.025.

In `bricks-c/`, quality passed 109/109 and CRT resolution passed 243/243. The screenshot `check-render-scale-quality-scene.png` shows the lamp sprites, brickwork, platforms, blob and native text. Unlit centre red rose to 92.74, lit to 25.87. At native scale the wide CRT mean luma was 0.0780. The separate stripe fixture passed 139/143. The original 15% brightness assertion failed for 50% CAS, whole-frame 50% and resize (150 vs 127.5), and sharp CAS (149 vs 127.5). These artifacts preserve those failures.

## Scale reference and final queue

The 15% rule in `RenderScaleQualityCheck.cs` compares the same lit room across render scales. It remains enforced there. The previous port also applied that rule to the encoded average of two-level grey bars. This was an incorrect extrapolation. `RenderScaleCheck.cs` instead draws diagonal lines and dots to the left and text at the upper right, checks the loss of high-frequency detail under scaling and compares UI pixels between native resolution, overlaid UI and whole-frame scaling. Those checks now use the reference regions and thresholds. The physical 1280?720 resize is measured at half resolution and the original viewport is restored. At 50% and 75% CAS the UI error was zero overlaid and 0.02031 and 0.01130 respectively for whole-frame scaling. The 50% scene gradient rose from 0.14092 to 0.15093 when sharpening was increased.

The original stripes still render in each mode. All eleven scaled comparisons with the native mean and their 15% verdicts are in the scale case's `observations` array, including the four outliers. They do not contribute passes. A separate CPU implementation of the C# CAS algorithm in `checks/cas_reference.rs` reconstructs the scene texels from the 38/217 byte levels and pixel-centre coverage at the actual scene width. It handles the bilinear prepass at 40%. A centred strip suffices because the bars are constant along Y. The checks compare RGB channels, mean, mean square and visible range. The maximum component difference permitted is two levels for CAS (as in C#), one for hardware linear filtering and zero for nearest or native. The observed maximum was one for the 40% CAS prepass and bilinear fallback, zero elsewhere.

CAS squares encoded colours before interpolation, then takes the square root. Consequently the encoded mean can rise as edges blend even when mean square stays nearly constant. At half scale the captured mean was 150.000 against a reference 149.972, mean square 0.37315 against 0.37287. With sharpness 1 the mean was 149.000 against 149.156. This explains why copying the room's mean-brightness test into the stripe case produced failures with a correct scaler.

The final hardware Edge queue (`final-c/checks-report.json`, `final-c/checks.json`) completed all 16 cases. It passed **1317 assessed assertions, with zero failures and three skips**. The state was `incomplete`, and the harness exited 1 because WebAssembly cannot run the two UI parts allocation probes and the Apple spring allocation probe. These require native `allocation-counts`. No browser or uncaptured device errors were observed. CRT contributed 243, quality 110 and scale 317 assertions. The focused scale report is `oracle-c/check-render-scale-report.json`. Browser evidence does not establish native backend parity or hidden-tab behavior.

The native command `cargo test -p horizon --example gallery2d --all-features --color never cas_reference::` passed all nine integrated CPU reference tests (`native-cas.log`). The GPU script inventory separately matches the 25 ignored declarations in `tests/adapter_paths/` by exact module and function. That script uses `--test adapter_paths --all-features`. The inventory comparison does not claim GPU execution.

## Reproduction

Set `CARGO_TARGET_DIR` to a dedicated absolute directory before packaging to retain the original bundles. Serve its web subdirectory with `python -m http.server 48393 --bind 127.0.0.1 --directory <path-to-web>`. With playwright-core resolvable from Node, run `node web/verify-browser.cjs http://127.0.0.1:48393/ target/web-evidence/new-run`. Supply route names after the output directory for a subset. A queue with failures or explicit skips returns nonzero. Each rerun needs a separate output directory to retain previous evidence.


The isolated Wasm build used `CARGO_TARGET_DIR=%LOCALAPPDATA%\HorizonWebPhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0`. The native test target was `%LOCALAPPDATA%\HorizonNativePhase1`, three jobs, incremental off, workspace dev debug level zero. Commands from the Rust root were

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 -All
powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 gallery2d
node web/verify-browser.cjs http://127.0.0.1:48393/ target/web-evidence/oracle-c check-render-scale
node web/verify-browser.cjs http://127.0.0.1:48393/ target/web-evidence/final-c gallery2d checks
```

The gallery matrix row selects `--no-default-features --features assets,gameplay,effects,editor,audio,tools,gamepad` for `wasm32-unknown-unknown`. The browser uses the installed Edge channel and the harness default seed 24301. The two verification servers were stopped after capture.

## Integrated Edge rerun on 20 December 2026

Evidence is under `%LOCALAPPDATA%\HorizonWebPhase1\evidence-20261220`. The build folders contain `build.log` and before/after SHA-256 inventories of sources, shaders, manifests and scripts. Concurrent edits can make an earlier package stale. Each browser run records the exact served bundle and harness hashes in `packages.json`. The loopback server checks those hashes again when serving files. Starting at `probe03`, a sibling `.sha256` inventory records the JSON and image hashes separately from the disposable browser profile. No screenshots or full browser logs are stored in the checkout.

The initial `build1` stopped at a missing terminal plugin NodeId import after six packages. In `probe01`, Edge did not start with the initial profile layout. The launcher now creates Local and Roaming AppData directories under the unique session folder. In `probe02`, real file drop, task save and GPU replacement worked, but composition on a bare canvas produced no task. The run failed. `ime1` then stopped at missing gamepad shoulder variants. After the menu correction, `ime2` built and verified hello_desktop_app. `probe03` observed trusted EditContext composition start, three text updates and composition end. File > Save stored the three Japanese characters exactly once with the expected nine UTF-8 bytes. Ordinary typing, background job completion, Escape, save and resize also worked. Both routes still exited together with status 1 because Edge warned about the Windows adapter power preference.

The Wasm bridge activates EditContext only for text widgets, preserving canvas keyboard focus, and translates UTF-16 selection offsets to byte positions. Hosts without EditContext can forward DOM composition when the canvas receives it. That fallback and physical IME candidate windows have no runtime evidence here. No real clipboard contents were read or written. The keyboard gamepad scene exercises the engine's keyboard bindings independently of hardware gamepad polling. Audio verification observes a separate analyser branch on the real mixer output, with the isolated Edge process muted. It does not measure sound pressure or speaker output.

### Package snapshots and browser outcomes

All runs below used installed Edge 159.0.4402.72 on a non-fallback NVIDIA Ampere adapter. Times are UTC on 20 December. Each fingerprint below is the first 16 hex digits of the corresponding packages.json SHA-256. Full bundle and source hashes remain in the evidence directory. The wrapper uses a fresh child profile and loopback-only package server for each invocation.

| Package and report | UTC start | Fingerprint | Observations |
|---|---|---|---|
| build2, confirm1 | 17:24:49 | ce0b2e4d3fc2e8e4 | Real EditContext commit, audio and destruction of the page-owned GPU device. A second physical device acquired more frames. |
| build2, scenes1/checks | 17:26:06 | 85e9ac230e2437fe | 1,675 passed, two failed and three skipped. Terminal updates and 17 scale observations across 1280x800, 960x640 and 761x521 also ran. |
| build2, matrix1/web_canvas | 17:26:58 | 98ea5f906f64cebc | All ten original routes started and rendered. Each original route recorded only the attributed adapter preference warning. The two supplementary routes are accounted for separately below. |
| build2, pads2 | 17:28:22 | d98c9b6642badb1d | The active indicators were idle, jump, special, fire, idle. |
| gallery3, gallery3-full | 17:32:22 | 09dc7ae3d90b45aa | All 16 cases at seed 24301, 1,677 assertions passed, zero failed and three native allocation probes skipped. Overall incomplete. |
| dock3, dock-live3 | 17:35:04 | b42379b5f8d3c2d5 | Additional eleventh route, real splitter drag, Explorer selection, editing, undo, tab docking and selection, restore and resize. |

Every listed browser invocation exited 1. All browser warnings remain in the raw result. The separate diagnostic classifier checks win32, the exact powerPreference text, a DevTools rendering entry with the same URL and line number, and the generated requestAdapter call in the served bundle. It cannot clear failures, skips, unattributed messages or WebGPU errors. The strict exit remains unchanged. The browser diagnostic self-tests passed 16/16, including near misses. The earlier source1 run identified the call at zero-based line 1406 of web_canvas.js.

In matrix1, web_canvas verified the fetched brush, a trusted dropped 1.77 brush, language persistence and the missing-include error. hello_desktop_app saved the entered task and background job after dismissing and reopening File. hello_game moved the measured player centre from 615.75 to 889.53. gameplay2d produced 9,322 and 36,104 lit samples before and after input. Those sample counts do not identify an individual shader or establish player location. ThreeBody saved Lagrange's triangle, reloaded from isolated browser storage, checked unreadable data, exercised a deliberate index-write quota error and saved again. The bank, dashboard, monitor, editor tools and gallery selector rows establish startup and rendering. The terminal and scale interactions are additional routes.

The first keyboard-pad attempt sampled the vertically reflected background. The second expected J to stay active under J+K. C# GamepadBindings.IsActive and the Rust binding model both give the larger chord priority. The final probe samples the actual painted buttons at design Y 218 and requires the single action to deactivate during the chord. The analyser in matrix1 recorded an AudioWorkletNode at 48 kHz, zero before input and 0.14914 peak after Space. The generated bundle at 19:20:47 SAST postdates the 19:15:23 audio change. The first separate audio1 and visibility1 runs also exited 1 with adapter warnings. The trusted tab events both occurred at acquisition 57 and the visible page reached 64 after return. The dom1 profile requested --disable-blink-features=EditContext but Edge still exposed EditContext. Preflight failed, so the DOM fallback remains unverified. No real hardware gamepad, physical IME, clipboard paste, OS popouts or other browsers were exercised.

The initial atlas sample counted [0, 0, 0, 0] because the fixed design coordinates were recorded before applying viewport scale. The retained canvas now records the original glyphs and sample bounds with the same viewport transform as readback. The first compositor still drops before reacquiring the faces. At 17:31:48 text3 (1280x800) counted [1809, 670, 1809, 670]. At 17:31:59 text3-design (1600x900) counted [2639, 1018, 2639, 1018]. Both passed 49/49 and exited 1 on the adapter warning. With the separate rich text correction, bold width changed from 61.130077 to 64.63008 against plain 60.58008 and equal 20.327345 height. The full corrected run included 549 scale, 214 quality, 243 CRT and 57 surface assertions, including CAS at 40%, FSR1/GSR1 default and sharpness limits and three surface cycles. The two UI parts allocation checks and Apple spring allocation check require native allocation-counts.

The initial dock1 package compiled, but dock-live1 timed out because a reserved empty centre placed Editor in the Explorer tab group. The corrected sample uses Editor as the centre before docking the other panes. dock-live2 verified snapshot restoration. In dock-live3, Ctrl+S saved a 0.24 split. Dragging grew Explorer from 306.72 to 391.72 pixels and Ctrl+L restored its original width. Selecting src/lib.rs replaced the 287-byte sample with 118 bytes. Select-all and typing reduced that to one byte. Undo restored 118 bytes. Dragging Inspector into Editor created one group and clicking each tab changed the active pane. Restoring the saved layout separated the groups and retained the open file. At 960x640 the tree width was 229.92 and the split remained 0.24. The snapshot is in memory only. The original ten-route baseline predates the additional CSV row.

### Reproduction and limits

From the Rust root use the installed Cargo bin directory on PATH. Use the dedicated C target, two build jobs, CARGO_INCREMENTAL=0 and CARGO_PROFILE_DEV_DEBUG=0. Resolve Cargo, rustup and playwright-core locations before redirecting child profile and temporary directories into scratch. Use a new output folder for each invocation. The [launcher instructions](../../web/README.md#optional-browser-verification) cover the default matrix and optional routes.

~~~powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA HorizonWebPhase1
$env:CARGO_BUILD_JOBS = '2'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 -All
powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 -Example gallery2d
powershell.exe -NoProfile -ExecutionPolicy Bypass -File web/build.ps1 -Example dock_workspace
cargo check --locked -p horizon --target wasm32-unknown-unknown --no-default-features --features assets,gameplay,effects,editor,audio,tools,gamepad --tests --example gallery2d --example dock_workspace --example web_canvas --example hello_desktop_app
~~~

The original build2 -All verified all ten bundles. gallery3, dock1, dock2 and dock3 were scoped rebuilds and each exited 0. The final Wasm source check exited 0 with compiler warnings (web-source.log). No native selector or dock tests ran in this batch. Static inventory and browser packaging both read web/examples.csv. The combined eleven-route package has not been rebuilt as one frozen snapshot. During build2 nine inventoried paths changed, including engine, platform, editor tooling and the browser harness. Later gallery3 and dock3 also overlap independent work. These results apply to the hashed bundles, not to subsequent checkout edits.
