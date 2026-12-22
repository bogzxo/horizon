# Windows 2D game workflows

## Reproduce

From the Rust root in Windows PowerShell, use the same target for packaging and execution. All PNGs, CSV measurements, per-process input scripts and logs go to a fresh directory under the user's local application data. The CPU verification process does not create a window. Each headed process holds the shared desktop mutex, with a 90-second acquisition limit. The only native window operation resizes the launched process's own window after checking its owner PID. Keyboard commands come from the engine's script player. No system-wide keyboard or mouse input is sent.

~~~powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\HorizonNativePhase1"
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
cargo build --locked --example three_body --example hello_game --example gameplay2d
if ($LASTEXITCODE) { throw 'Build failed' }
.\scripts\verify-games.ps1
~~~

Use -Cases verify for ThreeBody's numerical checks alone. Use `-Cases pickup` for a separate scoring launch. The default includes all six cases. The three original interactive runs require all eleven frames, a changed client extent, world and HUD contrast, before/after motion and case-specific observations. Every third pixel is sampled. The CSV counts central samples whose RGB change sums to over 18, adjacent colour edges, bright samples and the cyan centroid used for HelloGame. A size transition has no corresponding pixel and uses -1 for the delta. Review the associated PNGs for scene content. Captures are engine framebuffer readbacks. These runs do not measure throughput, presentation latency or OS input routing.

## Workflows and reference

- HelloGame follows samples/HelloGame/MainScene.cs. The player starts at the origin and moves at 340 units per second toward (180, 90). D and W approach the target, F toggles lighting twice and A moves left after resize. The Rust renderer switches shadows and ambient occlusion. The old path-tracing label described a feature this sample does not implement.
- Dungeon gameplay follows Horizon.Testing/Examples/Showcase/DungeonExample.cs. The custom Rust scene references the original dungeon map, sprites and layout. Walk, switch the lantern off and back on, fire a spark, switch the direct lighting pass, resize, walk and fire again. F compares lit and unlit output in this 2D port.
- ThreeBody follows samples/ThreeBody/MainScene.cs. Select A on the figure eight, pause, toggle the grid and velocity vectors, switch integrator, resume, follow the selected body, select preset 3, turn the reference frame and fit the view. Inspect the body inspector, state of the Pause button, integrator, clock, preset and frame labels alongside the rendered bodies. The independent --verify run must exit successfully and print its completion marker.

## Initial findings

The first run is preserved in %LOCALAPPDATA%\HorizonGames\first. ThreeBody --verify completed successfully. The dungeon displayed only detached sprites and a red startup error on a black background. Four qualified SceneNode2D references and six qualified component references went unresolved because the example factories registered only short names. The fix registers the exact authored names, leaves the scene file unchanged and checks for required components before starting. Tile images are loaded up front so a failed decode cannot silently erase the map. The runner rejects scene errors and checks tile detail inside the world separately from HUD contrast.

The first HelloGame capture series had no player motion in the initial two intervals. Deferring events and captures by four seconds reproduced this in fixed-hello. The runner verifies the actual player's direction on both sides of the resize.


## 20 December 2026 evidence

Evidence paths below are relative to `%LOCALAPPDATA%\HorizonGames`. Earlier directories are retained even when a process failed. The native build used the debug profile and locked dependencies.

- `fixed/verify/out.log` recorded 17 successful checks including three HIDL scenarios, orbital closure, conservation, a close encounter and time reversal. `fixed/three_body` contains eleven 1600?900 then 1024?673 frames. In frames 000, 002, 004, 005, 007 and 010 the inspector identifies A, Pause changes to Resume and back, the grid disappears, riding follows A, Random start replaces the figure eight, and turning view shows trails around moving bodies. The final HUD identifies Yoshida fourth order.
- `fixed/gameplay2d` shows the restored tiles and sprites. Frame 003 shows the darkened lantern, 005 shows the unlit rooms, 006 restores the lighting and 008?010 show the smaller window and moving camera. The number of bright world samples changes from 5,136 to 42,624 to 5,148 across frames 004?006. Animation can change pixels without moving the player. The extended runner also records the actual controller body position and velocity, camera, zoom, light flags, live sparks and steering in dungeon.csv. A missing or empty floor, decor, lava, walls or glow layer now fails scene setup.
- `browser-input` holds the separate Edge 159.0.4402.72 hardware WebGPU rerun on NVIDIA Ampere. With the web build directory served over loopback, run `node web/verify-browser.cjs http://127.0.0.1:48397/ <new-output-directory> gameplay2d hello_game` from the Rust root with playwright-core available. These bundles include qualified scene registration and image loading, prior to the additional layer guard. With D and F, the dungeon went from 10,284 to 27,232 adjacent edges and 5,715 to 36,117 bright samples. HelloGame's cyan centroid moved from x=639.7 to x=860.3. Both returned to lit output. No browser or GPU errors were recorded. These are application observations, independent of the earlier browser startup matrix.

## Final native rerun

The build above and `cargo test --locked -p horizon --example gameplay2d --example hello_game` succeeded after the shared settings compile fix. See `trace2-build.log` and `games-tests2.log`. All ten tests passed, including the authored dungeon integration test and nine HelloGame tests. The integration test checks the live lantern's world position against the hero plus (0, 3), the C# offset, as well as physics, camera, sparks and lighting. The executable compiled the input player's deferred key releases after the 14:55 change. The input source changed again during linking. This report covers the binaries built in that run.

The `trace2` logs explain the earlier movement failures. Focus stayed true. D scheduled from 5.20 to 5.73 was already over at the first update after the screenshot at runtime 5.8484. The new player kept D down for that update and emitted its release on the next one at 5.8618. The simulation step was capped at 0.25 s. The earlier dungeon check incorrectly required the first displacement to coincide with the input observation. The example samples the physics body before fixed updates, so the runner now requires positive displacement and velocity in the observation immediately following steering. The script and screenshot schedules stayed the same.

`./scripts/verify-games.ps1 -Evidence "$env:LOCALAPPDATA\HorizonGames\checked" -TimeoutSeconds 65` exited 0. Choose a fresh path for a repeat. All 33 frames retained a visible world and HUD across 1600?900 to 1024?673 resizing. The contact sheet is `checked/inspection.png`. Each game folder includes raw PNGs, input, logs, UTC resize time and frame measurements.

- HelloGame moved from (0, 0) through (85, 0) and (85, 85) to (-255.07, 85). Both lighting states were visible. The original captured run did not score. The additional pickup launch below verifies scoring on screen. The separate engine test collected a target and checked the resulting score label. Readback stalls limit how much simulation runs during a wall-clock hold.
- The dungeon body moved from (120, 280) to (128.63, 348.00), with camera Y following to 347.99. The 3? view stayed active, the lantern and lighting switched off and back on, and sparks were live before and after resize. See `checked/gameplay2d/dungeon.csv`.
- ThreeBody again passed all 17 self-checks. The selected inspector, pause and resume states, grid removal, changed integrator, riding view, replacement preset and turning view were visible. The world retained all three bodies after resize.


## HelloGame pickup and resize

Run `./scripts/verify-games.ps1 -Cases pickup -TimeoutSeconds 65` against the same standard HelloGame executable. The additional run reused the native build above, default seed and normal scene. No gameplay, clock or focus changes were made. The original 33 captures remain under `checked`.

The captures at 3, 7 and 11 seconds leave a gap for steering. D starts at 5 seconds for 0.53 seconds and W starts at 5.85 for 0.30. The script requests resize after the second capture. It requires a visible player moving right and up, the game score changing from zero to one before the second capture and persisting through the last, and the rendered score digit changing then staying identical at the smaller client size. The digit check uses the wide desktop HUD at the two tested sizes.

The run under `%LOCALAPPDATA%\HorizonGames\pickup\pickup` exited 0. At runtime 6.155 the player was at (177.28, 99.38) with score 1. The first two frames are 1600?900 and the last is 1024?673. The three actual HUDs show **Score: 0**, **Score: 1**, **Score: 1**. See `frame_000.png` through `frame_002.png`, `hud.png` for the reviewed crops, `frames.csv`, `resize.log` and `err.log`.

![Pickup HUD before collecting, after collecting and after resize](file:///C:/Users/bogdan/AppData/Local/HorizonGames/pickup/pickup/hud.png)


## ThreeBody scenario workflows

Run `cargo build --locked --example three_body`, `cargo test --locked -p horizon --example three_body` and `./scripts/verify-games.ps1 -Cases verify,scenarios` using the target settings above. The scenario run launches the ordinary game with `--select A` and uses its fresh evidence directory as the working directory. Native saves live in Scenarios there. It pauses, saves the figure eight with S, chooses the second preset, opens L, tries the damaged fifth entry and loads the valid third entry. It uses P twice, with a narrow resize and reset between captures. The P files in screenshots are independent of the scheduled frame readbacks.

The original loader accepted an empty document and silently discarded malformed bodies. The example now validates the complete scenario before replacing live bodies. Reset reuses the loaded snapshot and the heading identifies it. The browser refuses to overwrite a payload left out of the index and removes a newly written payload if its index update fails. Keyboard selection continues to use the sorted names, including the three bundled HIDL scenarios. The native list comes from the directory. Only browser saves require a separate index.

The native verification archived in `%LOCALAPPDATA%\HorizonGames\three-native-01` exited 0. All 17 self-checks passed. The focused example suite passed all three tests in `three-tests-03.log`, including all ten presets round-tripped through HIDL, malformed input and index handling, and a saved figure eight with absolute energy drift below 1e-9 over ten periods. After 20 periods the figure eight returned within 4.00e-7 simulation units and energy drift was 3.45e-15. The P captures in `scenarios/screenshots` are 1600?900 and 760?520. The smaller one shows all three bodies, the saved-001 title and the list in the lower right. The input trace records selected A, Lagrange's triangle still active after the malformed input, and saved-001 after both load and reset.

### Edge

The single `three_body` build used `assets,effects` under `%LOCALAPPDATA%\HorizonWebPhase1` with two jobs and incremental compilation disabled. Run `./web/build.ps1 three_body` and serve the packaged web root over loopback. The command `node web/verify-browser.cjs http://127.0.0.1:48397/ <fresh-evidence-directory> three_body` keeps one isolated browser origin through reload. See `%LOCALAPPDATA%\HorizonGames\three-edge-01` for the report, scenario and images.

The browser saved Lagrange's triangle as saved-001, verified both local storage records and reloaded on the same origin. With the payload temporarily missing, the figure eight stayed active. With an empty body list in its place, binary-and-intruder stayed active. Restoring the genuine payload loaded saved-001 with three bodies. The simulated storage failure intercepts only the scenario index write, throwing a quota exception through the production storage API. The original index survived, the new unindexed payload was removed and the next save appended saved-003. P explained browser capture. The report had zero browser or WebGPU errors. The 760?520 screenshot predates the adjustment moving the scenario list away from the top body onto a backed panel.
