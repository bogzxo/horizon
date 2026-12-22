# Native 2D gallery verification

Windows x86_64, 20 December 2026. The debug gallery ran on a separate Win32 desktop with its own real windows. The launcher sent no keyboard or pointer events. The scenes drove their own scripted inputs. All invocations used seed 24301, a requested 1600x900 window and a 120-second gallery deadline per scene. The outer launcher allowed 480 seconds for the suite or 155 seconds per individual case, followed by a close request and a 15-second grace period if needed. These runs measure correctness only.

## Full runs

The fresh default run in `default2/all/report.json` exited 0 with **1,317 passed, zero failed and three native allocation checks skipped**. With `allocation-counts` enabled, `instrumented/all/report.json` recorded **1,320 passed, zero failed, zero skipped** and process exit 0. The Edge WebGPU comparison in `target/web-evidence/final-c/checks-report.json` recorded 1,317 passed and the three expected native-only skips at the same seed. Each scene's total, including skips, agrees across these reports.

| Scene | Native passed | Edge passed | Edge skipped |
| --- | ---: | ---: | ---: |
| check-crt-resolution | 243 | 243 | 0 |
| check-render-scale-quality | 110 | 110 | 0 |
| check-render-scale | 317 | 317 | 0 |
| check-ui-parts | 67 | 65 | 2 |
| check-ui-apple | 16 | 15 | 1 |
| check-surface | 57 | 57 | 0 |
| check-tilemap | 23 | 23 | 0 |
| check-physics | 20 | 20 | 0 |
| check-particles | 7 | 7 | 0 |
| check-render-pipeline-2d | 45 | 45 | 0 |
| check-ui-text | 33 | 33 | 0 |
| check-ui-skins | 268 | 268 | 0 |
| check-ui | 15 | 15 | 0 |
| check-ui-layout | 38 | 38 | 0 |
| check-ui-controls | 25 | 25 | 0 |
| check-ui-navigation | 36 | 36 | 0 |

## Reproduction

From the Rust workspace, use the following build and gallery arguments. The local launcher ran the executable with the workspace as its working directory and used absolute report paths in distinct directories. The example below uses the same arguments on the current desktop. Let each process finish before rebuilding.

~~~powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\HorizonNativePhase1"
$env:CARGO_BUILD_JOBS = '3'
$env:CARGO_INCREMENTAL = '0'
$exe = "$env:CARGO_TARGET_DIR\debug\examples\gallery2d.exe"
$out = New-Item -ItemType Directory -Path "$env:CARGO_TARGET_DIR\gallery-$(New-Guid)"
$common = '--seed','24301','--resolution','1600x900','--check-timeout','120'
cargo build --locked --example gallery2d --features allocation-counts
if ($LASTEXITCODE) { throw 'Allocation build failed' }
foreach ($id in 'check-ui-parts','check-ui-apple') {
    & $exe --check $id @common --report "$out\$id.txt" --report-json "$out\$id.json"
    if ($LASTEXITCODE) { throw "Failed $id" }
}
& $exe --checks @common --report "$out\instrumented.txt" --report-json "$out\instrumented.json"
if ($LASTEXITCODE) { throw 'Instrumented gallery checks failed' }
cargo build --locked --example gallery2d
if ($LASTEXITCODE) { throw 'Default build failed' }
& $exe --checks @common --report "$out\all.txt" --report-json "$out\all.json"
if ($LASTEXITCODE) { throw 'Gallery checks failed' }
~~~

The gallery excludes skips from its assertion count and process exit code. Inspect per-scene skips even on exit 0. The optional allocator changes the executable, so retain separate reports and avoid adding the repeated UI assertions twice.

## Local evidence

The evidence root is %LOCALAPPDATA%\HorizonNativePhase1\gallery-evidence. Each run directory contains report.json, report.txt, stdout.log, stderr.log and exit.txt. The build logs and executable SHA-256 records are alongside the runs. The original default/all run had 1,269 passes, zero failures and three allocation skips across 16 scenes. Its 269 render-scale assertions preceded the analytical stripe checks.

The next default run in `final/all` exercised the integrated scaler comparator. It exited 18 with 1,299 passes, 15 failures in UI layout, three in navigation and three native allocation skips. This run preceded the UI allocation changes. The individual failures and skip labels remain in the report. Neither the process logs nor the JSON record a focus transition. Both the instrumented and fresh default runs subsequently passed all 38 layout and 36 navigation assertions. The earlier failure has no confirmed cause.

## Rendering evidence

The gallery's `check-render-scale` checked 317 assertions in `final/all`, `instrumented/all` and `default2/all`. For each of 12 stripe configurations it compared the central capture strip to a CPU reference, checking worst RGB error, channel mean, mean square and visible bar range. Worst RGB error was 1/255 for CAS 40% and CAS fallback and zero for the other ten configurations. Edge WebGPU at the same seed had the same worst errors in `target/web-evidence/oracle-c/check-render-scale-report.json`.

The historical comparison against the encoded native mean of 127.50 remains visible in both reports. CAS 50%, whole 50% and resize each measured 150.00. Sharp CAS measured 149.00. All four exceed the historical 15% band. CAS filters squared values, and the reference tests compare the expected filtered result. The old means are recorded as observations. The only differing stripe observation between the default native rerun and Edge `final-c` was automatic scaling, with means of 136.90 and 135.20 respectively. Both passed the historical band. Automatic scaling may choose different source extents. The Edge run used a different viewport, so identical full-frame pixels cannot be inferred.

The earlier Edge `camera-c` run reported 9 CRT, 8 quality and 4 scale failures. The three separate `culling-c` reports recorded 21, 8 and 4 respectively. In `bricks-c`, CRT and quality passed following the tilemap row fix and the same four scale mean differences remained. These are different builds with changes to assertions and scene content. The native build already included the tilemap fix.

## Allocations

The first native `allocation/check-ui-parts` process exited 2 with 65 passes, two failures and no skips. Its sibling `allocation/check-ui-apple` exited 0 with 16 passes and no skips. Both used the original gallery workloads. The readout allocated a fresh formatted string per value. The overlay created temporary subtree and GPU pass lists and repeatedly queued widget and style changes before layout.

The Rust readout now reuses its string, following the intent of `Horizon.UI/Components/Display/Readout.cs` while retaining Rust's formatting and growing for longer output. Like `Horizon.UI/Diagnostics/PerformanceFace.cs`, the face refreshes readouts and graphs in place. It reuses temporary storage for the timeline median and GPU pass ranking, recalculating from each sample. The UI walks the live subtree to invalidate measurements and queues each mutable widget and style once per layout. This leaves the redraw and change checks in place.

| Original gallery workload | Before, allocations | Before, bytes | After, allocations | After, bytes |
| --- | ---: | ---: | ---: | ---: |
| 2,000 numeric and text readout updates | 2,000 | 16,000 | 0 | 0 |
| 200 full and compact cycles | 4,212 | 1,899,456 | 0 | 0 |
| 240 spring iterations | 0 | 0 | 0 | 0 |

The two isolated reruns in `allocation2/check-ui-parts` and `allocation2/check-ui-apple` exited 0 with 67 and 16 passes and no skips. The complete instrumented run repeated those results. The three additional pass labels are the only additions to the default rerun's set of passed assertions.

The separate native test command `cargo test --locked -p horizon --features allocation-counts --test ui_allocations` passed both changing-input tests. After warmup, 2,000 numeric updates alternating extreme negative and positive values and 200 full/compact cycles alternating between two preloaded samples each recorded zero allocations and zero bytes. The readout alternates f32::MIN with positive multiples of 0.25 at two decimal places and ends at 499.75. The two samples alternate between 60 and 120 FPS, with 32 timeline slices per loop. The world pass changes from 5 ms to 2 ms around the 3 ms overlay pass, moving the nested lights row as the order changes. The test reads the displayed FPS on every cycle and checks that the UI generation advances. These counts cover rewriting the faces. Input snapshot collection, first layout, rendering and growth beyond previously used capacity are outside that measurement.

The focused UI suite passed 16 tests, including numeric precision and signs, refreshing timelines and pass order, and UI runtime behavior. Reproduce with `cargo test --locked -p horizon-ui --lib -- refresh_tests:: readout_tests:: runtime::tests::`.
