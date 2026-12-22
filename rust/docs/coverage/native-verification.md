# Native verification baseline

Windows x86_64, 2026-12-20, SAST. Cargo 1.100.1 from the user Cargo bin directory, `CARGO_BUILD_JOBS=2`, existing dev profile with debug information disabled. The source stayed frozen for this baseline. This is a correctness run. Build times and test durations are not performance measurements.

Logs and per-test indexes are under `target/astra-integration/native-baseline/` in this Rust workspace. See `results.txt` for timestamps, exit codes and free bytes. PowerShell merges stderr with stdout. A blank native diagnostic can appear as `System.Management.Automation.RemoteException`. Counts below come from the Rust harness summaries.

| Run | Command | Exit | Passed | Failed | Ignored | Failing targets | Log |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| all | `cargo test --workspace --all-features --no-fail-fast` | 101 | 1989 | 88 | 62 | 34 | `all.log` |
| default | `cargo test --workspace --no-fail-fast` | 101 | 1984 | 89 | 62 | 35 | `default.log` |
| examples | `cargo test -p horizon --examples --no-fail-fast` | 101 | 23 | 1 | 0 | 1 | `examples.log` |

## Workspace results by package

Each column group includes unit tests, integration tests and doctests. Repeated tests across configurations are independent runs, so the groups should not be added together. The default workspace turns off root allocation counting, bridge native transport and particle GPU support. See `all-features.txt` and `default-features.txt` from Cargo's feature tree. Ignored tests were left alone. No GPU opt-ins, windowed demonstrations, benchmarks or browser builds were requested by these commands.

| Package | All passed | All failed | All ignored | Default passed | Default failed | Default ignored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| horizon | 355 | 8 | 12 | 355 | 8 | 12 |
| horizon-atlas | 64 | 1 | 0 | 64 | 1 | 0 |
| horizon-audio | 20 | 0 | 0 | 20 | 0 | 0 |
| horizon-bridge | 140 | 6 | 1 | 135 | 7 | 1 |
| horizon-camera | 2 | 0 | 0 | 2 | 0 | 0 |
| horizon-content | 90 | 0 | 0 | 90 | 0 | 0 |
| horizon-core | 26 | 0 | 1 | 26 | 0 | 1 |
| horizon-docking | 6 | 2 | 0 | 6 | 2 | 0 |
| horizon-graphics | 111 | 3 | 14 | 111 | 3 | 14 |
| horizon-hidl | 146 | 6 | 0 | 146 | 6 | 0 |
| horizon-input | 27 | 0 | 0 | 27 | 0 | 0 |
| horizon-layout | 12 | 2 | 0 | 12 | 2 | 0 |
| horizon-lighting | 32 | 3 | 13 | 32 | 3 | 13 |
| horizon-particles | 27 | 0 | 1 | 27 | 0 | 1 |
| horizon-physics2d | 93 | 3 | 8 | 93 | 3 | 8 |
| horizon-scene | 7 | 0 | 0 | 7 | 0 | 0 |
| horizon-syntax | 115 | 10 | 0 | 115 | 10 | 0 |
| horizon-terminal | 90 | 5 | 0 | 90 | 5 | 0 |
| horizon-text | 73 | 1 | 0 | 73 | 1 | 0 |
| horizon-tilemap | 33 | 2 | 1 | 33 | 2 | 1 |
| horizon-tooling | 14 | 0 | 2 | 14 | 0 | 2 |
| horizon-tween | 24 | 0 | 0 | 24 | 0 | 0 |
| horizon-ui | 482 | 36 | 9 | 482 | 36 | 9 |

## Workspace doctests and example workflows

- **all** ran 23 doc harnesses with 4 passed, 0 failed and 18 ignored.
- **default** ran 23 doc harnesses with 4 passed, 0 failed and 18 ignored.

The gallery input and editor workflows live in root integration targets and run with both workspace configurations. The additional example harness command compiles and runs the examples' own test functions with defaults. An empty harness is not a demonstration of working UI.

| Run | Target | Passed | Failed | Ignored |
| --- | --- | ---: | ---: | ---: |
| all | `tests\editor_tools_workflows.rs` | 50 | 3 | 0 |
| all | `tests\gallery_input.rs` | 2 | 0 | 0 |
| all | `tests\platform_contracts.rs` | 188 | 0 | 0 |
| default | `tests\editor_tools_workflows.rs` | 50 | 3 | 0 |
| default | `tests\gallery_input.rs` | 2 | 0 | 0 |
| default | `tests\platform_contracts.rs` | 188 | 0 | 0 |
| examples | `examples\acrylic_bank.rs` | 0 | 0 | 0 |
| examples | `examples\dock_workspace.rs` | 0 | 0 | 0 |
| examples | `examples\document_tabs.rs` | 0 | 0 | 0 |
| examples | `examples\editor_tools.rs` | 0 | 0 | 0 |
| examples | `examples\gallery2d.rs` | 0 | 0 | 0 |
| examples | `examples\gameplay2d.rs` | 0 | 0 | 0 |
| examples | `examples\hello_desktop_app.rs` | 12 | 1 | 0 |
| examples | `examples\hello_game.rs` | 9 | 0 | 0 |
| examples | `examples\sales_dashboard.rs` | 0 | 0 | 0 |
| examples | `examples\surface_probe.rs` | 0 | 0 | 0 |
| examples | `examples\system_monitor.rs` | 0 | 0 | 0 |
| examples | `examples\three_body.rs` | 0 | 0 | 0 |
| examples | `examples\web_canvas.rs` | 2 | 0 | 0 |

## Failure comparison

88 failures occurred in both runs. See `all-failures.tsv` and `default-failures.tsv` for package, target, test and log line. Differences do not establish a cause. Feature-gated tests can be absent from the other run.

### Defaults only

- horizon-bridge `tests\csharp_layout.rs` - `a_stride_wider_than_the_row_is_read_by_stride_as_the_csharp_reader_does`

## Follow-up after the baseline

The three commands above ran serially from 13:40:17 to 13:50:11 SAST. The only detected intervening verification-script edit was to compare-2d.ps1, unused by these commands. The following changes came after the baseline. They do not retroactively change its numbers.

- **Transition coverage.** C# `Engine/Scenes/SceneManager.cs` renders the transition over the finished frame. Rust `GameEngine::tick` places the manual transition on `frame.presentation` after scene drawing. The old test counted the cover as an additional world quad and expected the swap before showing the outgoing scene fully covered. The revised test checks one scene draw, partial cover in both directions, the final fully covered outgoing frame, a fully covered first incoming frame and removal of the cover. The persistent world's identity and callbacks are still checked.
- **Close requests.** `Horizon.Platform.Desktop/Window/DesktopWindow.cs` sets a pending close flag and asks `Events.MayClose` before exiting. Rust `SceneCommands::close` likewise allows a veto. The host's existing consume-and-check logic now lives in `GameEngine::process_close_request`. The regression verifies both the pending and accepted states. A separate case verifies that a veto consumes only one request.
- **Stack and catalog.** C# `SceneManager.Depth` counts the scenes below the active one, matching Rust `layers.len().saturating_sub(1)`. A successful replacement has depth zero and cannot pop. An empty entity list has nothing to draw. The catalog fixture now loads a named Text2D component, verifies the actual component text and still requires rendered geometry. The invalid scene must still leave the original live.
- **Browser readback.** The initial Edge report contained 46 `surface Bgra8Unorm has no copy usage` failures. For captures on surfaces lacking COPY_SRC, the presenter renders the entire final pipeline into a same-format texture with copy and sampling usage. The wgpu nearest blitter presents it once, without blending. The existing asynchronous staging path strips padded rows and converts BGRA to top-down opaque RGBA. Direct surface copies, detached outputs and frames without capture retain their existing paths. The fallback supports the same 8-bit RGBA/BGRA formats as the readback codec. The CPU regression checks padding and channel order. Actual browser results belong to the browser owner.
- **World canvas ownership.** The first native rerun with the authored sign confirmed that the component loaded but the world frame was empty. `Frame::transformed` took the world canvas out of the frame, swapped it back into the local variable after the callback and dropped it. Restoring that variable to the frame preserves earlier geometry, the camera draw and subsequent drawing. The nested transform regression checks translated and scaled clipping bounds, five retained world quads and an independent UI quad in screen space. The intermediate Edge report in `target/web-evidence/capture-c/checks-report.json` had zero copy-usage errors but still had failed image checks before this fix. That report does not validate the corrected output.

The browser owner subsequently reported Edge surface 57/57, pipeline 45/45 and layout 38/38 with the canvas fix. Four scale brightness cases remained open in that run (CAS 50%, sharp CAS, whole 50% and resize). The scoped native checks below do not evaluate GPU image quality.

### Scoped reruns

Earlier attempts were interrupted by compilation errors in `hidl_lex.rs` (E0521) and `windows_pipe.rs` (E0277). The run before canvas restoration passed all six runtime cases and four of five replacement cases. The remaining failure was the empty world geometry assertion, retained in the final run. Subsequent checks use the shared C drive target with three build jobs and incremental compilation disabled. Logs are under `target/astra-integration/native-baseline`.

| Scoped command | Result | Log |
| --- | --- | --- |
| `cargo test -p horizon --all-features --no-fail-fast --test runtime --test scene_replacement` | 7 runtime and 5 replacement tests passed, including the nested canvas and authored Text2D checks | `scene-canvas-c.log` |
| `cargo check -p horizon --all-features --lib --test runtime --test scene_replacement --target wasm32-unknown-unknown --message-format short` | Passed with warnings | `canvas-wasm-c.log` |
| `cargo test -p horizon --all-features --no-fail-fast --lib capture::tests` | 5 passed including padded BGRA rows, 102 filtered out | `capture-canvas-c.log` |

Scoped rustfmt checks passed for `src/engine.rs`, `src/platform.rs`, `src/capture.rs`, `tests/runtime.rs` and `tests/scene_replacement.rs`. These 17 native passes do not replace a full workspace rerun.
