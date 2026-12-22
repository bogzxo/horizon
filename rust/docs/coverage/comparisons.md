# Horizon 2D: C# vs Rust comparison matrix (phase end)

Status: runner and plan only. **Nothing here has been run.** No C# build, test, test discovery, app, benchmark, GPU, window or browser use happened while writing the runner or this file. The only checks made were the Windows PowerShell 5.1 parser (0 errors on `compare-2d.ps1`, `compare-2d\lib.ps1`, `compare-2d\windows.ps1`, `compare-2d\images.ps1`), an AST pass that found no unresolved command name, an ASCII scan, `Import-PowerShellDataFile` on `matrix.psd1`, and a read of the two catalog files against the id patterns the runner uses (43 C# ids, 41 Rust ids). The two blocks of C# 5 code the runner compiles with `Add-Type` (window driver, image diff) and the C# check harness under `scripts/compare-2d/checks2d/` (a project and one `Program.cs`) have **not been compiled or built**; the harness was only read against the original `Horizon.Testing` sources it reuses. Host facts below come from read-only queries (`dotnet --list-sdks`, `rustup show`, WMI, `Get-Command`, `Get-Counter -ListSet`). There are no results in this file and none may be claimed from it.

Scope: 2D and UI only. Out: all 3D, ray and path tracing, upscalers, Hex, HIDL v1, Wasm and browser. The production inventory lives in `engine.md`, `ui.md` and `reference.md`; this file is only how to measure.

Files: `scripts/compare-2d.ps1` (the runner), `scripts/compare-2d/lib.ps1` (parsers, statistics, check and discovery validation), `scripts/compare-2d/windows.ps1` (the opt-in window driver), `scripts/compare-2d/images.ps1` (image comparison), `scripts/compare-2d/checks2d/` (the 2D-only C# check harness, section 7) and `scripts/compare-2d/matrix.psd1` (data: what is paired, what is not confirmed equal, the C# test classes). Nothing in the helpers runs at load. `scripts/verify.ps1` is a different script owned elsewhere; it runs the Rust tests and checks, this one compares against C#.

## 1. Host and tools (2026-12-17 snapshot, project tooling refreshed 2026-12-20)

| Item | Found | Consequence |
| --- | --- | --- |
| .NET SDKs | `10.0.402`, `11.0.100` | `global.json` (here and one level up) pins `11.0.100-rc.2.26504.105`, `rollForward: latestMajor`, `allowPrerelease: true`. SDK 10 cannot build `net11.0`; `11.0.100` is expected to resolve. The runner runs `dotnet --version` inside the C# root and refuses a non-11 SDK. |
| .NET runtimes | `Microsoft.NETCore.App` 8.0.15, 10.0.13, 11.0.0; WindowsDesktop the same | `net11.0` needs 11.0.0: present. |
| C# projects | `Horizon.Tests`, `Horizon.Testing`: `net11.0`, `LangVersion preview`, nullable, unsafe; tests use xunit 2.9.3, runner 3.1.5, Test.Sdk 18.10.1 | No `ReadyToRun` or AOT: C# runs tiered JIT. Warm-up intervals are dropped for that reason. |
| Rust | stable `rustc` and `cargo` 1.100.1 (LLVM 23.1.5), host `x86_64-pc-windows-msvc`; targets host and `wasm32-unknown-unknown`; components cargo, clippy, rustfmt, rust-std | Binaries are in `%USERPROFILE%\.cargo\bin`, **not on `PATH`** in an agent shell. The runner prepends it for its own process only. |
| Rust profile | workspace has `[profile.dev] debug = 0` only | `--release` is cargo's default release (opt level 3, no LTO). State it with every result. |
| GPU | NVIDIA GeForce RTX 3060, WMI driver `32.0.16.2114` | WMI `AdapterRAM` is a 32-bit field, not VRAM; take VRAM from `nvidia-smi`. |
| Present | `vulkaninfo`, `nvidia-smi`, `dotnet-counters`, `dotnet-trace`, `dotnet-gcdump`, `dotnet-dump`, Edge, `node`, `python`; the `GPU Process Memory` counter set | Per-pid VRAM may be readable (`-GpuMemory`). |
| Project tool | `target/tools/bin/wasm-bindgen.exe` exists | Both web packagers check the CLI version against `Cargo.lock` at packaging time. The CLI was not executed. |
| Absent | Chrome, `PresentMon`, `renderdoccmd`, `wasm-pack`, `hyperfine`, `cargo-flamegraph`, llvm-tools, PowerShell 7 (`pwsh`) | See section 10. The runner is written for 5.1 and 7, but only 5.1 was parser-checked. |

## 2. Commands

Run from `horizon\horizon\rust`. Without `-Execute` the runner validates arguments and prints every command, environment value, path and bound, and exits 0. It starts nothing and writes nothing.

```powershell
# 1. plan only (default workload: sprites)
.\scripts\compare-2d.ps1

# 2. paired timing and capture, four gallery workloads, 3 repetitions, 20 s each; paired pictures are diffed
.\scripts\compare-2d.ps1 -Workload sprites,ui-layouts,ui-controls,pacing -Stage Timing,Capture -Execute -Build

# 3. the paired native samples (all five rows of matrix.psd1)
.\scripts\compare-2d.ps1 -Sample * -Stage Timing,Capture -Execute -Build

# 4. self-check suites: Rust gallery2d --checks, and the 14 allowlisted C# 2D check scenes through the overlay harness (section 7)
.\scripts\compare-2d.ps1 -Stage Checks -Execute -Build
.\scripts\compare-2d.ps1 -Stage Checks -Side Rust -Execute -Build                # one side only

# 5. what the C# test filter selects, nothing run; then the tests (which repeat the discovery gate first)
.\scripts\compare-2d.ps1 -Stage Discover -Execute
.\scripts\compare-2d.ps1 -Stage Tests -Execute

# 6. separate opt-in allocation pass (C# HORIZON_LOG_ALLOCATIONS; Rust --features allocation-counts build)
.\scripts\compare-2d.ps1 -Workload pacing -Stage Allocation -Execute -Build

# 7. live resize and idle wake on the event-driven samples (default), window driver on the run's own window only
.\scripts\compare-2d.ps1 -Stage Resize -DriveWindows -Execute -Build
.\scripts\compare-2d.ps1 -Sample system-monitor -Stage Resize -DriveWindows -ResizeSizes 1280x720,800x600 -ResizeCaptures -Execute -Build

# 8. Rust GPU diagnostics (opt-in HORIZON_GPU_DIAGNOSTICS=1, Rust timing runs), reported apart from the C# GPU line
.\scripts\compare-2d.ps1 -Workload sprites -GpuDiagnostics -Execute -Build

# 9. pictures with a masked strip and a finer tile grid
.\scripts\compare-2d.ps1 -Workload ui -Stage Capture -DiffTiles 8x6 -DiffIgnore 0,0,1600,32 -Execute -Build

# 10. paired A/B for a performance-sensitive Rust change: an older gallery2d.exe against the new build, interleaved
.\scripts\compare-2d.ps1 -Workload sprites,ui-controls -RustBaselineExe D:\old\gallery2d.exe -Execute -Build

# 11. compare Rust medians with an earlier results.json (host, duration, interval and build mode must match)
.\scripts\compare-2d.ps1 -Workload sprites -Baseline <earlier>\results.json -Execute -Build

# 12. scripted input on every side (same grammar in both engines), e.g. to press F in particles
.\scripts\compare-2d.ps1 -Workload particles -InputScript .\my-input.txt -Stage Timing,Capture -Execute -Build

# 13. Rust only, flags with no C# counterpart (never counted as matched)
.\scripts\compare-2d.ps1 -Workload sprites -Side Rust -Resolution 1280x720 -SpriteCount 2000 -Seed 0x5EED2D01 -Execute -Build

# 14. build the checks overlay from the current sources and stop: nothing is launched, no check runs (section 12)
.\scripts\compare-2d.ps1 -Stage Checks -Side CSharp -Execute -Build -BuildOnly -MaxCpu 4

# 15. compile-only type check of the embedded C# and of the checks overlay (no build, nothing run; section 10)
.\scripts\compare-2d\typecheck.ps1
```

Stages (`-Stage`, several allowed):

| Stage | What runs | Reported |
| --- | --- | --- |
| `Timing` | Each pair, `-Repetitions` times per side (default 3), interleaved C#, Rust (and RustBaseline) so drift hits all alike | wall seconds, per-loop turns/s, ms/turn and worst turn from the engines' own log lines, memory peaks, optional VRAM, optional Rust `[Gpu]` figures |
| `Capture` | One picture, or a series (`-ShotCount`, `-ShotEvery`), per pair and side, in runs separate from Timing because readback costs frame time. Same-size C# and Rust pictures are then compared (section 6) | path, bytes, width, height, SHA256, image-difference metrics, tile table, diff and side-by-side PNGs |
| `Checks` | C# overlay `Horizon.Testing.exe --allow <14 ids> --report <file> --report-json <file>` (the overlay harness, section 7); Rust `gallery2d --checks --report <file> --report-json <file> --check-timeout <s>` | per-scene held/failed/skipped, failure text, skip reasons; any failed check or report problem is a failure, any skip is "unavailable" |
| `Allocation` | C# gallery pairs with `HORIZON_LOG_ALLOCATIONS`; Rust builds a second time with `--features allocation-counts` into `cargo-alloc\` and runs `check-ui-apple` and `check-ui-parts` | C# bytes per turn; Rust check result only. Without the feature the two Rust checks report "Requires native --features allocation-counts", which is recorded as unavailable, never as a pass |
| `Discover` | `dotnet test --list-tests` with the 2D filter. Builds `Horizon.Tests` (which compiles 3D code), executes no test | selected tests per class, a list file, and failures for an empty selection, a class that selects nothing, an unexpected class, or a test name that looks 3D |
| `Tests` | Discovery first; if it is clean, C# `dotnet test` over the 2D and UI classes of `matrix.psd1` (section 7) | TRX counts and failed test names. Rust tests are not run here: use `scripts\verify.ps1 -Test` |
| `Resize` | Window driver on the run's own window; needs `-DriveWindows` (section 5) | window-reported client sizes and confirm times, Render loop intervals per phase, optional picture sizes |

Exact commands the runner issues (paths expand under the output root):

| Step | Command |
| --- | --- |
| Rust build | `cargo build --release --offline --locked --example <gallery2d or sample>` in `horizon\rust`, `CARGO_TARGET_DIR=...\cargo` (`cargo-alloc` plus `--features allocation-counts` for the allocation stage). `-AllowLockUpdate` drops `--locked` and may rewrite `Cargo.lock`. |
| C# build | `dotnet build <project> -c Release --artifacts-path ...\csharp --disable-build-servers -p:RestoreConfigFile=...\nuget.offline.config -p:NuGetAudit=false -nologo -v:minimal` in `horizon\horizon`, for `Horizon.Testing` (gallery pairs), the harness `scripts\compare-2d\checks2d\Horizon.Testing.Checks2D.csproj` (checks) and each sample project |
| Rust gallery run | `gallery2d.exe --scene <id> --resolution <WxH> [--quit-after <s+5> as a backstop]`, cwd the per-run folder (assets are embedded, so the folder is empty) |
| C# gallery run | `Horizon.Testing.exe <id>`, cwd its own folder |
| Sample runs | the sample exe or example with the row's `Args` (`--backdrop none` for the three UI samples) |
| Discovery | `dotnet test Horizon.Tests.csproj -c Release --artifacts-path ...\csharp-tests --disable-build-servers -p:RestoreConfigFile=... -p:NuGetAudit=false -nologo -v:minimal --list-tests --filter <classes>` |
| Tests | `dotnet test Horizon.Tests.csproj -c Release --artifacts-path ...\csharp-tests --disable-build-servers -p:RestoreConfigFile=... -p:NuGetAudit=false --filter <classes> --results-directory ...\runs\<id>\tests --logger "trx;LogFileName=tests-2d.trx" --blame-hang-timeout 5m` |

## 3. The matrix: what is paired

Gallery ids are the intersection of the two catalogs outside the Checks level, read from `Horizon.Testing/Host/TestCatalog.cs` and `examples/gallery2d/catalog.rs` each run, so the list cannot go stale. `meshes` and `pathtraced` are excluded as 3D. The runner prints the ids that exist on one side only.

At the time of writing the shared ids are: quickstart, sprites, shapes, input, gamepads, camera, entities, tweens, transitions, tilemap, particles, fluid, ui, ui-layouts, ui-controls, ui-skin, touch-input, lighting, post, town, dungeon, village, pacing, terminal. Only in C#: meshes, pathtraced, check-geometry-visibility, check-environment-probe. Only in Rust: render-scale, check-particles.

A shared name does not prove equal work. These ids still run and capture, but never enter a ratio until a person has compared the paired pictures and the scene controls (`matrix.psd1`, `GalleryIncomparable`). The reasons below are what source reading found on 2026-12-20, after the samples and engine owners' latest changes; nothing was run.

| Id | What is closer now | What still differs or is unconfirmed |
| --- | --- | --- |
| `tilemap` | Rust loads `examples/world/town.tmx` by default (B and F edit tiles, M switches to the check fixture), the file the C# example's header names | scene controls, camera start and animation timing on each side; that C# loads the same file at run time |
| `fluid` | Rust builds the three basins as `PhysicsWorld` fluid groups with the same 7000 hose limit and 300 a second rain | rain is CPU in Rust and GPU-simulated (`PhysicsParticleSimulator2D`) in C#; water and sand source rates not confirmed equal |
| `particles` | both: 65,536 slots a side, CPU left and GPU right, paired 4000-particle bursts at speed 350 every 1.5 s with autobomb, 8000 at 500 for a click | autobomb is off at start on both, so an unscripted run draws no particles (press F on both with `-InputScript`); the Rust GPU side is fed from a CPU staging simulator; gravity sign follows each side's coordinate convention |
| `terminal` | | both sides spawn a real shell in a pty; child process cost and shell start-up are not controlled |
| `gamepads` | | both use a virtual pad, but the scene also reads physical pads when present |

Everything else is a candidate only. Whether two scenes do equal work is unverified until the captures of the first real runs are read.

Native samples (rows of `matrix.psd1`):

| Id | C# project | Rust example | Window | Mode | Quit flag C# / Rust |
| --- | --- | --- | --- | --- | --- |
| `hello-game` | HelloGame | `hello_game` | 1600x900 | game | no / no |
| `hello-desktop-app` | HelloDesktopApp | `hello_desktop_app` | 960x640 | application | no / yes |
| `acrylic-bank` | AcrylicBank | `acrylic_bank` | 1360x860 | application | yes / yes |
| `sales-dashboard` | SalesDashboard | `sales_dashboard` | 1440x900 | application | yes / yes |
| `system-monitor` | SystemMonitor | `system_monitor` | 1180x760 | application | yes / yes |

The Rust quit flags for the first three came from the samples owner (the examples parse `--quit-after`, `--shot`, `--vsync` and `--log-loops` through `CaptureOptions::from_env().with_args(...)`) and a read of the sources; no example was run. `-Bound QuitFlag` needs a flag on every side asked for, so `hello-desktop-app` still cannot use it.

Application mode is event driven: a frame is drawn only when something asks, so the Render rate there is idle redraw demand, not throughput. Read it as "how often did the program ask", not "how fast can it draw". Where a program has its own `--quit-after`, passing it also switches that sample to game mode, so the default bound is the input script.

## 4. Equivalent conditions and bounded exit

Both engines read the same variables (`WindowManager.cs`, `GameEngine.cs`, `src/capture.rs`, `horizon-input/src/script.rs`). The runner sets them only around `Start-Process` and restores them afterwards; every other managed `HORIZON_*` variable is cleared for the child, and other inherited `HORIZON_`, `DOTNET_`, `COMPlus_`, `WGPU_`, `RUST_`, `CARGO_` and `NUGET_` values are recorded in `results.json`.

| Control | Setting |
| --- | --- |
| Build | Release on both; Rust is cargo's default release profile |
| Frame pacing | `HORIZON_VSYNC=off` (overrides a sample's own `VSync=true`) |
| Audio | `HORIZON_AUDIO=off` unless `-AudioOn` |
| Loop log | `HORIZON_LOG_LOOPS=<-LogLoopsSec>` on timing runs |
| Capture | `HORIZON_SCREENSHOT=<dir>\shot.png@<s>` (series: `@<s>+<count>x<every>`), capture runs only |
| Input | `HORIZON_INPUT_SCRIPT=<per-run copy of -InputScript>`; the grammar is identical in `Horizon/Input/InputScript.cs` and `horizon-input/src/script.rs` (`2.0 tap A`, `key:J`, `chord`, `quit`) |
| Allocation log | `HORIZON_LOG_ALLOCATIONS` is read by C# only; set only in the Allocation stage |
| Editor bridge | `HORIZON_EDITOR_BRIDGE` is cleared in the environment of every child the runner launches, and only there, so no run auto-connects to an editor; an inherited value is recorded in `results.json` |
| Rust GPU diagnostics | `HORIZON_GPU_DIAGNOSTICS=1`, Rust timing runs only, only with `-GpuDiagnostics` (section 9) |
| Window | each program's own size; C# `Horizon.Testing` is fixed at 1600x900, so `-Resolution` other than that needs `-Side Rust` |

Bound (`-Bound`): `Script` (default) writes a per-run input script whose last line is `<s> quit`, which both engines read; the Rust gallery additionally gets `--quit-after <s+5>` as a backstop. `QuitFlag` uses the program's own `--quit-after` where both sides have one. `Kill` has the runner stop its own pid at the duration and records `boundedBy=hard-kill`. Resize runs have no input script and no quit flag (either would keep an idle program busy); the driver posts `WM_CLOSE` and the runner stops its own pid only if the program ignores it (section 5). Every other run also has a hard timeout of `-TimeoutPaddingSec` past the duration (default 60). A timeout is a failure, never a result. The runner stops only pids it started, with `taskkill /PID <pid> /T /F`, never by name.

## 5. Live resize and idle wake (`-Stage Resize -DriveWindows`)

Opt-in twice: the stage, and `-DriveWindows`, which says the runner may resize and close the one window of each process it starts. Without both nothing is touched. `-InputScript` is refused here because scripted input would wake an idle program.

What the driver may touch. Only top-level windows whose owner process is the process this run started or a descendant of it (rebuilt from parent ids every two seconds; a child counts only if it started no later than its parent, so a reused id cannot pull in a stranger). The native code checks the owner again before every call. It never matches a title, never sends mouse or keyboard input (no `SendInput`), never changes the foreground window, never touches a window that existed before the run, and needs no elevation. Console host windows are skipped by class name. It makes three calls on that window: `GetClientRect`/`GetWindowRect` to read sizes, `SetWindowPos` (size only, no move, no z-order, no activation, asynchronous so a hung program cannot block the runner) and `PostMessage(WM_CLOSE)`. The calling thread is set per-monitor DPI aware for the duration of each call (this thread, this process, restored afterwards) so sizes are physical pixels.

Scenario, in order, times in seconds on the runner's stopwatch:

| Phase | What happens | Default |
| --- | --- | --- |
| wait | find exactly one eligible window, seen twice in a row; none in time or more than one is a failure | up to 40 s |
| idle | nothing is done; the loop log shows what the program does with nothing asking it to draw | 10 s |
| request, confirm | ask for a client size from `-ResizeSizes` (bounded 320x240 to 3840x2160, up to 8, in order); poll about every 100 ms until the window reports exactly that client size; re-ask up to three times; failure if unconfirmed | up to 5 s |
| settle | nothing is done again; the loop log shows the recovery | 6 s each |
| final idle | a last quiet stretch | 8 s |
| close | `WM_CLOSE`; the program has the grace period to leave, past that the runner stops its own pid and records a failure | 10 s |

Default sizes are 1280x720, 960x600, 1600x900 for every side. A window that is minimized or maximized, lost, or owned by an unexpected process stops the run with a named failure.

What is recorded, kept apart on purpose:

- **Window feedback**: `windowConfirmSec`, from the request to the window system reporting the size. It includes the asynchronous dispatch and about 0.1 s of polling. It is not frame latency and says nothing about when a frame was drawn.
- **Loop evidence**: Render intervals from the program's own loop log, stamped on arrival at the runner. A line is used for a phase only when its whole interval lies inside the phase with 0.5 s of tolerance for polling and program-side buffering; intervals that might touch a neighbour are left out and counted as arrived but not used. The first `-WarmupIntervals` are dropped. Per phase: intervals counted, median turns per second, median ms per turn, worst turn. A count of 0 means no whole interval was logged there, which is not a rate of 0; an event-driven program may log nothing while idle.
- **Picture evidence** (`-ResizeCaptures`, a separate run per pair and side because readback perturbs idle): a series from 3 s on, one picture per second or slower. For each confirmed step the first picture written after the confirmation (by file time) has its size compared with the confirmed client size. Rust detached captures may sample an offscreen target, so a different size is reported, not judged.
- Events with times (`window-found`, `request`, `confirmed`, `unconfirmed`, `close-request`, ...) are in `results.json` under `resize`.

The default pairs are the event-driven samples. Pairs in game mode (gallery ids, `hello-game`) render continuously, so their idle phases are not idle; the report says so. There is no wake-latency number, no verdict, and no ratio: this stage supports reading, not scoring.

## 6. Image comparison of paired captures

After the Capture stage, the first picture of each C# run is paired with the first of the Rust run (series in file-name order) and compared only when width and height are equal. Nothing is scaled, cropped or aligned; unequal sizes are reported as not compared and listed under `unavailable`. `-NoImageDiff` skips it.

Per pair: share of differing pixels, mean absolute difference (overall and per B, G, R channel, 0 to 255), RMSE, PSNR (empty when identical), maximum difference, a histogram by each pixel's largest channel difference (0, 1-4, 5-16, 17-64, 65-255; these bins describe, they are not thresholds), the bounding box of differing pixels, and a tile grid (`-DiffTiles`, default 4x3) with each tile's rectangle, mean difference and differing share, plus the five most different tiles. `-DiffIgnore x,y,w,h` masks rectangles (for example the host selector or performance pill that only one side draws) out of every number; masked pixels are painted violet in the difference picture and the rectangles are recorded. Alpha is ignored; files that are byte-identical are flagged.

Outputs under `runs\<id>\images\<pair>\`: `<pair>-shotN-diff.png` (difference times `-DiffAmplify`, default 4, a picture-only setting) and `<pair>-shotN-side-by-side.png` (C#, Rust, difference). Metrics are in `results.json` under `imageComparisons`. No parity threshold is applied and none is implied: the numbers are for deciding where to look. Equal-looking numbers still do not prove equal work, and pairs marked incomparable in `matrix.psd1` say so beside their numbers. Scenes animate by wall clock and RNG, so even identical code is expected to differ somewhat.

## 7. Checks, discovery and the C# tests

### Checks, 2D only

There is no route in the runner that runs a 3D scene. The two ways the original gives for running C# checks do not work for this:

- `Horizon.Testing --checks` queues every Checks-level scene, including the 3D `check-geometry-visibility` and `check-environment-probe`, and cannot be filtered.
- `Horizon.Testing <check-id>` starts the scene as an ordinary example. `TestHost.UpdateState` only calls `JudgeCheck` while a `--checks` run is in progress (`checksLeft` is set), so a check started by id is never judged, prints nothing and writes no report; it does not exit.

So the C# half uses a harness, `scripts\compare-2d\checks2d\Horizon.Testing.Checks2D.csproj` plus its `Program.cs`. It is a build overlay, not part of any solution, and nothing under `Horizon.Testing`, `Horizon.Tests` or any other project is touched:

- The project compiles the original `Horizon.Testing` sources in place (`Compile Include` links, original `Program.cs` excluded) with the same five project references and copies `shaders\` and `Assets\` as the original does. The assembly is named `Horizon.Testing` although the project and its output folder are `Horizon.Testing.Checks2D`: `Horizon`, `Horizon.UI` and `Horizon.Terminal` grant `InternalsVisibleTo` to that name only, and the original sources use those internals (`DeferredRenderer2D.FramePathTraced`, UI overrides of `protected internal` members, ...). Compiled under the name `Horizon.Testing.Checks2D` the same sources fail with `CS0122` and `CS0507` (seen with `scripts\compare-2d\typecheck.ps1 -OverlayAssemblyName Horizon.Testing.Checks2D`), so the name is not cosmetic. No project grant is edited. The 3D check sources are compiled because the original catalog names them; they are never instantiated.
- Its `Program.cs` repeats the original `Main` for `--checks` (same working directory, platform install, window `Default1600x900`, vsync off, 240 updates a second, no check timeout, same `PerformanceOverlay`) and calls the original `TestHost.RunChecks`. The one difference is the list of scenes the `TestHost` is given: those named by `--allow`, which the runner takes from `matrix.psd1` `CSharpChecks2D`. Nothing is imitated: the scenes, their assertions, `JudgeCheck`, the `[Checks] ...` lines, `Environment.ExitCode = report.Failed` and `CheckReport` are the original code.
- Before anything starts the harness refuses (exit code 2, no window) an empty allowlist, an unknown id, an id that is not a Checks-level scene, an id on its own 3D denylist, an id whose `Shows` list names 3D (`Mesh3D`, `Renderer3D`, `Frustum`, `EnvironmentProbe`, `Voxel`, ...), or an id named twice.
- It writes the original `CheckReport` with its own `ToText()` and `WriteJson()` to the files given by `--report` and `--report-json`, from the `ChecksDone` event that the original raises and the desktop never subscribed to.

Allowlist (14): `check-tilemap`, `check-physics`, `check-ui`, `check-ui-layout`, `check-ui-controls`, `check-ui-navigation`, `check-ui-skins`, `check-ui-parts`, `check-ui-text`, `check-ui-apple`, `check-surface`, `check-render-scale`, `check-render-scale-quality`, `check-crt-resolution`. Not run: `check-geometry-visibility` and `check-environment-probe` (3D) and `check-render-pipeline-2d` (a mixed scene: two of its four passes, and its tracer assertions, drive `LightingMode.PathTraced`; path tracing is out of scope, and the scene is never executed here. Add it to `CSharpChecks2D` to run it). The runner reads the catalog each run, checks every allowlisted id is a Checks-level id and prints any Checks-level id in neither list, so a new scene is seen and not run by accident. The Rust gallery still has its own pipeline check, so that scene shows as "only in Rust".

Differences from the original `--checks` run, all of them:

1. Only the allowlisted scenes run, so the totals, the `[Checks] P of C` line and the exit code cover only them.
2. A report file is written (the original desktop writes none).
3. A different build of the same assembly name hosts the same code, with the entry point of the harness `Program.cs` (namespace `Horizon.Testing.Checks2DHarness`) instead of the original `Program`; anything that depends on the entry type would see that. Not looked for beyond the sources named above; the overlay has been type-checked, not built or run (section 10).
4. The example skin and render-scale memory files are not read (the original skips them for checks too).
5. A different executable folder, `...\csharp\bin\Horizon.Testing.Checks2D\release` (the program in it is `Horizon.Testing.exe`), so state files written beside the exe do not share a folder with the gallery build.

If the harness cannot be built, or does not behave as above: the C# half reports `exe-missing` or a report failure and nothing is substituted. The fallback is to run the Rust half alone (`-Side Rust`) and to read C# check results by hand from the selector, which are not reported to the runner. A `--checks` run of the unmodified program is deliberately not offered, because it would execute 3D scenes.

What stands in for the part of `check-render-pipeline-2d` that has no ray in it. Source reading only; no test was run. The scene reads back a frame from a real GPU in four passes (Fast with the tracer asked for, Fancy direct, Fancy traced or its documented fall back, Fast again) and checks per pass: the renderer is on the pipeline it was put on, the path it took (`DeferredFancy`, `DirectForward` or `OffscreenFast`), whether the tracer ran, the frame size, that the frame is neither black nor blown out, that the lamp lights the floor (fancy only), that the sprite and the label are drawn, and that the second Fast frame equals the first. Neither `RenderPipeline2DTests` nor `Pass2Rendering2DTests` reads a frame back (a search of the other test folders for render read-back found only image decoding, key bindings and pacing hits, 3D foliage and bridge tests, none read in full), so the picture checks (brightness, lamp, sprite, label, Fast-again equality) have no independent portable counterpart found and stay uncovered; the Rust gallery has its own pipeline check for them. The decisions that do not need a GPU are covered by eight methods of `RenderPipeline2DTests`, which are in the test filter by name (`matrix.psd1` `CSharpTests`): `Renderers_default_to_fancy_and_do_not_force_optional_effects`, `Pipeline_setting_is_per_renderer_instance_with_no_global_state`, `Choose_selects_expected_real_rendering_path` (12 rows: every pipeline, deferred or not, window and target size, which path), `Path_capabilities_match_buffers_and_passes`, `ShouldPreallocateOffscreen_skips_upfront_gpu_allocation_for_fast_2d_only`, `MatchesOutputSize_clamps_degenerate_extents_safely`, `Fast_2d_initialize_and_resize_allocate_no_offscreen_framebuffer_or_technique` and `Fast_deferred_renderer_bypasses_BeforeResolve_and_still_captures_children`. The last one sets `Lighting = LightingMode.PathTraced` on a Fast renderer, which is a field write, and asserts that the tracer did not run (`FramePathTraced` false, no light cells); it enters no tracer code, and it is the headless counterpart of the first pass. The ninth method of the class, `Choose_renderer_overload_respects_FollowWindow_and_Renderer3D_depth_protection`, constructs a `Renderer3D` and is excluded by name (it also matches the 3D name gate), which is why the class is no longer listed whole. The tracer assertions (`lit.FramePathTraced`, `PathTracing.CascadeCount`, `GraphicsFeature.PathTracedLighting`, the fall back) have no 2D-only independent test and are not covered.

Checks the runner makes on both sides: a readable `report.json`; no scene missing, unexpected or twice; counts that add up; for C#, the printed `[Checks]` lines, the final summary line, the exit code (the failed total) and `report.json` agreeing scene by scene. Any of those failing is a failure; a skipped check or an `unsupported` scene is listed under `unavailable` and never counted as a pass; a check that never finished is a failure. No report is synthesised from text.

No input script is used for the checks: it attaches a scripted gamepad that a navigation check could see, so a timed `quit` would not be truthful to the original behaviour. The window stays the original 1600x900. A hung check ends at `-CheckRunTimeoutSec` (default 3600 s) when the runner stops its own pid; the original desktop run has no check timeout either.

### Discovery (`-Stage Discover`, and always before `-Stage Tests`)

`dotnet test --list-tests` with the filter below lists what it selects without executing a test. It still builds `Horizon.Tests`, which compiles the 3D projects it references. Failures: an empty or unreadable selection; an entry of `matrix.psd1` (a namespace, a class, or `Class.Method`, where a theory row `Class.Method(args)` belongs to its method) that selects no test (a wrong name); a selected test whose class is not in the list (the `~` filter is a substring match, so `...EaseTests` would also select `...EaseTestsExtra`); a selected test name matching `Mesh3D|Renderer3D|Voxel|RayTrac|PathTrac|Dlss|Fsr|Xess|Streamline|Bepu|Physics3D|Foliage|Weather|Gltf`. The class check is skipped for a custom `-TestFilter`; the 3D check is not. A method-level entry is a substring too, so a longer method name that starts with it would also be selected and fail the class check by name only when its class is unlisted; the eight method names in use are unique within their class. If a selected test name matches the 3D words, the gate says so and the run stops instead of guessing. When the gate fails, `-Stage Tests` records a `not-run` failure and executes nothing. The selected names are in `tests-discovered.txt`.

### C# `Horizon.Tests`: SDK, filter, exclusions

SDK: `11.0.100`. A filter cannot shrink the build: `Horizon.Tests.csproj` references `AutoVoxel`, `Horizon`, `Platform.Desktop`, `UI`, `Tooling`, `Terminal`, `HIDL` and the hot-reload projects, so 3D code still compiles; the filter limits only what runs. 3D, ray, foliage, weather, navigation, voxel, mesh and Bepu physics tests (`Foliage/`, `Weather/`, `Navigation/`, exploration and first-person under `Gameplay/`, all of `Physics/`, most of `Rendering/`, `Graphics/Temporal*`, DLSS, FSR, XeSS, ray, Streamline and path-tracing tests) are excluded by listing only the classes below. Each included file was searched for 3D symbols (`Mesh3D|Renderer3D|Voxel|RayTrac|PathTrac|Dlss|Bepu|Physics3D|Foliage|Weather|GltfLoader`): zero hits, except `Pass2Rendering2DTests` and `RenderPipeline2DTests`. `Pass2Rendering2DTests` has one line, `typeof(PathTracedLighting2D)` in a theory data property that no test uses, so it is kept whole. `RenderPipeline2DTests` is listed by method (below) because one of its methods constructs a `Renderer3D`. Both files were searched for `GraphicsDevice`, `Vulkan`, `Window`, `ReadBack` and `Capture(`: the only hits are a comment, an entity override and the excluded method, and `RenderPipeline2DTests` states itself as headless; the bodies of the `Pass2Rendering2DTests` tests were read by outline only, so a device need there is not ruled out. `HotPathTests` has 3D symbols and is excluded, and so is the Renderer3D method of `RenderPipeline2DTests`. Class names for the UI files are assumed equal to their file names, which discovery now checks.

The class list is no longer written here: it is `scripts\compare-2d\tests-reviewed.csv` (one row for each of the 622 classes, with the reason for every exclusion) and the eight method entries of `CSharpTestMethods` in `matrix.psd1`; section 13 has the counts and the exclusions.

The filter is each entry prefixed `FullyQualifiedName~` and joined with `|`; `-TestFilter` replaces it. Tests that open a window or device can fail on a locked or headless desktop; a failure there is evidence about the host, not the engine.

## 8. Isolation: every path under `rust\target\compare-2d` (git-ignored)

The runner refuses an `-OutputRoot` outside `<rust>\target`.

```
cargo\ cargo-alloc\     CARGO_TARGET_DIR of the normal and the allocation-counts Rust builds
csharp\ csharp-tests\   dotnet --artifacts-path (no bin\ or obj\ in any C# source folder)
dotnet-home\ nuget-cache\ nuget-plugins\   DOTNET_CLI_HOME and NuGet caches, for the child dotnet only
nuget.offline.config    one source: the existing global packages folder (or -NuGetSource)
runs\<id>\<run>\        stdout.log stderr.log input.txt shot*.png report.json report.txt per run
runs\<id>\images\<pair>\  diff and side-by-side PNGs of paired captures
runs\<id>\tests-discovered.txt  the tests the 2D filter selects
runs\<id>\results.json  results.csv  summary.md   whole invocation
```

Nothing is installed or downloaded. Cargo runs `--offline --locked` and still uses the user's `CARGO_HOME` for its registry cache. The C# restore uses only the offline config (`<clear />` plus the packages folder, no source mapping, `NuGetAudit=false`); a missing package fails the restore by design. No profile, registry, `PATH` or config file is changed. `--disable-build-servers` leaves no MSBuild or compiler server. Horizon.Testing writes `examples_skin.*` and `examples_render_scale.*` beside its exe, inside `csharp\`.

## 9. Reading results honestly

Definitions:

- **wall**: `wallSec`, process start to exit, startup and teardown included. Not a frame time. `wallMinusRequestedSec` is derived and labelled as such.
- **frame**: parsed from `<loop> at <n> a second, <x> ms a turn (<y> at worst)`. Turns per second, mean CPU work per turn, worst turn per interval. The first `-WarmupIntervals` (default 1) are dropped, then the median of rate and ms and the max of worst are reported. This is loop CPU work, not present latency and not GPU time. C# loops are Render, Logic, Physics, Simulation; Rust loops are Render, Update, Fixed, Draw. Only `Render` is paired.
- **window feedback**: the client size the window system reports and how long that took (section 5). Not a frame time.
- **gpu and vram**, each in its own scope and never divided by another:
  - C# `GPU <x> ms a frame` and `device <x> MB in use of <y>` (engine log lines).
  - Rust `[Gpu] queue_ms=<ms|unavailable> allocator_bytes=<n|unavailable>`, only with `-GpuDiagnostics`, on stderr about once a second while rendering, parsed after warm-up. `queue_ms` is the latest completed GPU queue interval around the 2D pipeline, excluding capture and present, in milliseconds. `allocator_bytes` is wgpu `total_allocated_bytes`: bytes of allocator state, not VRAM capacity and not a per-frame allocation. `unavailable` samples are counted and never turned into zero; a run with no `[Gpu]` line, or only `unavailable`, is listed under `unavailable` (an older `-RustBaselineExe` will usually have none). Timing runs only.
  - `-GpuMemory` adds the OS per-process dedicated-VRAM counter where it returns a value for the pid. System-wide `nvidia-smi` memory is device-wide and goes only in the hardware header.
- **memory**: OS working set, private bytes and CPU time, peak of samples every `-SampleSec`.
- **allocation**: only from the Allocation stage. C# bytes per turn is never compared with Rust, whose counters give check pass or skip only.
- **capture**: existence, size, width, height and SHA256, then the same-size image comparison of section 6.

Rules the runner enforces:

- A run is valid when it exits 0 (or is stopped as expected under `Kill`), does not time out, and has at least two measured Render intervals.
- A ratio is printed only when both sides have at least `-MinValidRuns` valid runs (default 2) and the pair is not incomparable. It states the numbers and whether the min..max ranges overlap. It never says faster, slower or pass. No ratio is formed between a GPU figure of one runtime and a GPU figure of the other.
- Anything not printed or not readable is left empty and listed under `unavailable`. Unavailable counters, skipped checks, unrun halves and incomparable workloads are never counted as success.
- `-RustBaselineExe` and `-Baseline` flag a Rust change against an older build only past `-RegressionPct` (default 10) and when the ranges do not overlap. Otherwise the verdict says the difference is within the spread.
- Rust-only flags (`-SpriteCount`, `-Seed`, `-UiCache`, a non-default `-Resolution`) are refused with C# and mark the run unmatched.
- Prebuilt executables (`-RustExe`, `-CSharpExe`) record `prebuilt (not verified)` as the build mode.

Exit codes: `0` nothing failed and nothing was unavailable; `1` a build, run, timeout, check, discovery, resize or test failed (see `failures` in `results.json`); `2` usage or setup error; `3` nothing failed but something was unavailable or skipped.

Each result row carries host hardware and driver, git head and dirty count of each tree, `cargo`, `rustc` and `dotnet` versions, build mode, workload, requested resolution (C# fixed; never read back from the window), requested duration, repetition, command, cwd, managed environment, `wallSec`, exit code, timeout flag, bounded-by, capture path, size and hash, parsed loops, memory peaks and notes.

## 10. Verification gaps and limitations

1. **First execution, 2026-12-20: C# Discover, C# Tests and the overlay build only (section 12). No timing, capture, check, allocation or resize run, no sample, no Rust build, no GPU work has been run.** Before that: parser, AST and ASCII checks, and the compile-only type check of `scripts\compare-2d\typecheck.ps1` (2026-12-20; the compilers ran, no program, test, sample, GPU work or build did, output only under `target\compare-2d\typecheck`):
   - `windows.ps1` C# (`HorizonWin2D`) and `images.ps1` C# (`HorizonImageDiff2D`, with `System.Drawing`): compiled clean, no warning, with the .NET Framework `csc.exe` at `/langversion:5`, the compiler `Add-Type` uses on 5.1. This proves they compile, not that they behave.
   - The checks overlay (`checks2d\Program.cs` plus the 62 original `Horizon.Testing` source files): clean under assembly name `Horizon.Testing`, with the SDK's Roslyn `csc.dll` (SDK 11.0.100) against the `Microsoft.NETCore.App.Ref` 11.0.0 pack and the engine assemblies already on disk. Under the name `Horizon.Testing.Checks2D` it failed with 6 errors (`CS0122`, `CS0507`, all missing `InternalsVisibleTo`), which is why the overlay's assembly name is `Horizon.Testing`. **The engine assemblies it was checked against are stale**: `Horizon.dll` 2026-12-15 10:47, `Horizon.Terminal.dll` 2026-12-12 23:02, third-party assemblies from the last `Horizon.Testing` build, while the newest engine source is later (2026-12-15 11:02 at the time of the check). The pass therefore shows the harness code and the original sources agree with those assemblies; it does not show they compile against the engine as it is now. The authoritative check is `dotnet build` of the overlay project, which is **deferred**: it restores and builds all five engine projects, which a full build and the offline restore make, and none is allowed in this stage. Re-run `typecheck.ps1` after the next build of the engine: it needs no other change.
   - Section 12 supersedes the stale-assembly caveat and the deferral for the overlay: it has now been built from the current sources.
   - The 3D check sources are compiled by the overlay type check, as they are by the original `Horizon.Testing`; nothing is instantiated.
   - Expect the first real execution to find bugs. If an embedded C# source fails to compile at run time the stage reports `driver-unavailable` or lists the picture pairs as not compared, and nothing else is affected.
2. **Resize and idle wake rest on assumptions to check at the first run.** That each program creates exactly one eligible top-level window; that `SetWindowPos` is honoured (a program that clamps or ignores the size gives `resize-unconfirmed`, an explicit failure); that `WM_CLOSE` ends each program cleanly; that event-driven programs print loop-log lines while idle (if not, idle shows a count of 0, which is not a rate of 0); that stdout and stderr reach the redirected files without long buffering. There is no wake-latency or frame-latency number, only window feedback and loop intervals, and `PresentMon` is absent.
3. **C# window size is fixed** (`Default1600x900` for the gallery), so a size sweep through a start-up size is Rust-only; live resizing through the driver works on both.
4. **C# has no timed quit.** The bound is the input-script `quit`; Rust `HORIZON_QUIT_AFTER` exists but is not read by C#. Both clocks start at the first update, not at process start.
5. **Rust samples now take `--quit-after`** (samples owner, read from source); `hello-desktop-app` has none on the C# side, so `-Bound QuitFlag` stays unavailable for it. A quit flag also switches a sample to game mode.
6. **C# checks go through a harness, not the original executable** (section 7). It has been type-checked (item 1) and not built; if it does not build or run, there is no C# check result and none is faked. It runs 14 of the 17 C# check scenes.
7. **Allocation.** Native `--features allocation-counts` enables `measure_thread_allocations` for spring, readout and overlay assertions; a per-thread snapshot measures calls and cumulative bytes, distinct from resident memory. It installs a global allocator, so keep this feature and `--all-features` out of baseline timing runs; the runner uses a separate target directory. Default and wasm builds report the unsupported observations as skips. Rust counts cover selected synchronous check loops only, so there is no Rust bytes-per-turn to put beside C#. C# allocation logging also changes the workload.
8. **GPU.** Rust `[Gpu]` is a once-a-second sample of the latest completed queue interval, not every frame; the C# line has another scope. There is no shared hardware timestamp and no cross-runtime GPU ratio.
9. **No presented-frame timeline.** `PresentMon` is absent; both logs report loop work, not present-to-present intervals. Installing it is a user decision.
10. **Browser scope.** The runner excludes browsers. See the [web workflow](../../web/README.md#browser-workflows) for the separate gallery query and JSON result channel.
11. **Capture parity is manual.** Image metrics describe differences between two pictures; they do not establish equal work. Chrome that only one side draws should be masked with `-DiffIgnore`. Detached captures sample an offscreen target in Rust; framebuffer checks hide gallery controls. Series pictures are paired by file-name order, which is assumed to match across the two engines.
12. **C# restore from the global packages folder only.** A missing package fails the build; supply `-NuGetSource` explicitly rather than allowing a download.
13. **Host `pwsh` (PowerShell 7) is absent**, so the 7 side of "5.1 and 7" is unchecked.

### 2026-12-20 gallery scope

See [reference.md](reference.md#4-horizontesting-mapping-2026-12-20) for the source mapping and remaining gaps. Shared names alone do not establish equivalent workloads; section 3 lists, per id, what source reading found closer and what still differs for tilemap, fluid and particles. They stay out of ratios until a person has compared captures and controls. Separate readback work from steady-state presentation. Check reports separate skipped observations and record the gallery seed. No timing, screenshots, rendering comparisons, window driving or check runs were performed in writing this file.

Still to route through the lead: whether the original `Horizon.Testing` may one day get an id filter for `--checks` and a report option (the harness would then be unnecessary); whether `check-render-pipeline-2d` counts as in scope; a resolution flag or variable for C# `Horizon.Testing`; a timed-quit variable read by C#; confirmation that every event-driven program prints loop-log lines while idle and that `WM_CLOSE` closes it; the Rust `[Gpu]` line landing in the build the runner uses (opt-in, read from the engine owner's description, not from source).

## 11. Live comparison: preconditions and timing protocol

Applies to every `-Execute` run, and to a person reading the numbers. Nothing here is checked by the runner except where it says so; the runner records the host in `results.json` so a result can be judged against it later.

**Machine and desktop**

- An interactive, unlocked Windows desktop session of the user who runs the script. Both engines create a real window and a Vulkan device (the Rust side wgpu). A locked screen, a disconnected remote session or a service session can fail window creation or present, and a failure there is a result about the host, not the engine.
- No elevation, no global install. The only things written are under `rust\target\compare-2d` (section 8); a missing tool is reported, never fetched.
- One monitor for the run, at the DPI and scale it normally has, recorded with the result. The window driver sets its own thread per-monitor DPI aware so sizes are physical pixels, but a window moved across monitors of different DPI changes the client size; the driver never moves a window and a person should not either. The C# gallery is fixed at 1600x900, so a monitor smaller than that clips the window and breaks size-based comparisons.
- GPU and driver as in section 1 (RTX 3060, driver `32.0.16.2114`), recorded with each run. The same driver, the same power plan (plug in the laptop or the desktop's normal plan; record it) and a machine that has been idle long enough to settle its clocks. Close other windows, browsers, capture tools and anything else that draws or computes (no video playback, no game launcher, no other GPU work, no indexer or antivirus scan started on purpose). Do not use the machine during a run: input to another window, a notification, or a screensaver changes what is measured. Turn off screen saver and sleep for the duration.
- No other Horizon, `dotnet` or `cargo` process the runner did not start should be busy. The runner stops only its own pids; it does not close a stranger.

**Both programs**

- Release builds on both sides (section 4), built by the runner with `-Build` so the binaries and sources match; prebuilt executables are labelled `prebuilt (not verified)`.
- `HORIZON_VSYNC=off`, `HORIZON_AUDIO=off`, `HORIZON_EDITOR_BRIDGE` cleared and every other managed variable cleared in the child only, input only from `-InputScript` (the same grammar in both engines). Anything inherited that the runner does not manage is recorded.
- No editor or Hex process should be running that a program could connect to; the bridge variable is cleared, but a person should not rely on that alone while comparing.

**Protocol for timing runs**

1. Warm-up: the first `-WarmupIntervals` loop-log intervals of every run are dropped (JIT tiering on the C# side, shader and pipeline creation on both). A run with fewer than two measured Render intervals is invalid.
2. Repetitions: at least 3 per side (the default), more when ranges overlap. A ratio needs `-MinValidRuns` valid runs on both sides; fewer prints the numbers and no ratio.
3. Interleaving: the sides alternate per repetition (C#, Rust, then the baseline if given) so thermal and background drift lands on all of them.
4. Duration: the default 20 s per run at the default `-LogLoopsSec 2` gives about 10 loop-log intervals, one of them dropped as warm-up (the runner refuses a duration under `(warm-up + 2) * -LogLoopsSec`); a short run is a smoke test, not a result.
5. Cool-down: a person who needs one waits between pairs; the runner does not sleep. A thermally throttling machine is visible as a drifting median over repetitions and should be read as no result.
6. Report the host, git heads, build mode, workload and parameters with every figure. Report medians with min..max, not a single run.
7. A/B of a Rust change: interleave the old and new `gallery2d.exe` (`-RustBaselineExe`), same machine, same session; flag only past `-RegressionPct` with non-overlapping ranges.

**Protocol for idle and resize (section 5)**

1. Only the event-driven samples are idle; game-mode programs render continuously and say so.
2. Nothing but the driver touches the window: no mouse over it, no keyboard, no other window moved over it. The run does not set the foreground window.
3. Idle phases are 10 s, 6 s per settle and 8 s final by default. Do not shorten them below a few loop-log intervals; a phase with a count of 0 is "no whole interval logged", not a rate of 0.
4. Pictures (`-ResizeCaptures`) and loop evidence are separate runs, because readback perturbs idle.
5. Window feedback time is not frame latency, and there is no wake-latency number.

**Allocation and checks**

- The allocation stage is its own run with its own build: Rust in `cargo-alloc` with `--features allocation-counts`, C# with `HORIZON_LOG_ALLOCATIONS`. Do not read timing from an allocation run, and do not compare C# bytes per turn with Rust.
- Checks (section 7) open a 1600x900 window on C# and run unattended; the machine should be left alone until the report is written. A hung check ends at `-CheckRunTimeoutSec`.
- The C# test stage opens windows or devices in some tests (section 7); run it on the same unlocked desktop and keep it apart from timing runs.

**Browser**

- Browsers are out of scope for the runner. Browser comparisons, the gallery query and the JSON result channel are described in the [web workflow](../../web/README.md#browser-workflows). If one is run beside this, it is a separate session: Edge is installed on this host and Chrome is not (section 1), a headed browser and a native run must never overlap (both use the GPU), and the browser's own throttling of background tabs and its frame cap make its numbers a different kind of figure, never divided into the native ones.

## 12. First execution: C# discovery, C# tests and the overlay build (2026-12-20)

Scope: the C# reference batch only. No window was opened by the runner, no sample, gallery or check was started, nothing of Rust was built, no GPU workflow ran. The 3D, ray tracing and mixed-check exclusions of this file held: the filter has no 3D class, and `check-render-pipeline-2d` was neither run nor selected. The tests themselves are headless unit tests; whether any of them opens a device was not observed (the run finished in 9.7 s).

Host and SDK: AMD Ryzen 5 5600X, RTX 3060 (driver 32.0.16.2114); `dotnet --version` in `horizon\horizon` = `11.0.100` (the `global.json` pin `11.0.100-rc.2...` resolved to the installed `11.0.100` through `rollForward latestMajor`). Git head of the C# tree `b836fc4d`, 889 changed paths (other agents' work in the tree was built as it stands, nothing was stashed or reset).

Commands (run from `horizon\horizon\rust`; with `-File` a comma list in `-Stage` is passed as one string and rejected, so the runner is started with `-Command "& .\scripts\compare-2d.ps1 ..."`):

```
compare-2d.ps1 -Stage Discover,Tests -Execute -TestTimeoutSec 3600 -MaxCpu 4
compare-2d.ps1 -Stage Checks -Side CSharp -Execute -Build -BuildOnly -MaxCpu 4
```

Bounds: MSBuild `-maxcpucount:4` of 12 logical processors, `--disable-build-servers`, offline restore, hard timeouts, output only under `rust\target\compare-2d`. Disk D: free was 30 GiB just before the run, 23.7 GiB after the test build and 22.2 GiB after the overlay build (about 6 GiB and 1.5 GiB). The `target` folders are kept.

| Step | Result | Artifacts |
| --- | --- | --- |
| Discover | exit 0, 232 tests in 27 classes, 0 problems (no empty selection, every `matrix.psd1` entry selected something, no unexpected class, no 3D test name) | `runs\20261220-114145\tests-discovered.txt`, `tests-discover\stdout.log` |
| Tests | exit 0, 232 executed, 232 passed, 0 failed, 0 skipped / not executed; test time 9.7 s | `runs\20261220-114145\tests\tests-2d.trx`, `tests-run\stdout.log`, `results.json`, `summary.md`; whole-run log `runner-discover-tests.log` |
| Fresh build of `Horizon.Tests` | built from scratch into `csharp-tests\` (the folder did not exist); `Horizon.dll`, `Horizon.UI.dll`, `Horizon.Terminal.dll`, `Horizon.Platform.Desktop.dll`, `Horizon.Tests.dll` dated 13:41 to 13:43 on the day, no copy of an earlier build reused | `target\compare-2d\csharp-tests\bin\Horizon.Tests\release` |
| Overlay build | exit 0 in 126 s, 0 errors, 6 warnings (all `CA2255` on module initializers in `Horizon.Platform.Desktop` and `Horizon.Terminal`, not in the overlay); the type-check pass of section 10 therefore now stands against current assemblies | `runs\20261220-114842\build-csharp-Horizon.Testing.Checks2D\stdout.log`, `build-only.json`; program `target\compare-2d\csharp\bin\Horizon.Testing.Checks2D\release\Horizon.Testing.exe` (not launched) |

Overlay output against the original host: every file of `Horizon.Testing\Assets` (73) and `Horizon.Testing\shaders` (3) is in the output with an identical hash. The output has 178 asset and 156 shader files in all, the rest being the engine's own, which the project references copy as they do for the original. The original sources were compiled in place, `Program.cs` excluded: since the earlier reading the original `Program.cs` (uncommitted, someone else's) gained three standalone modes (`--geometry-visibility`, `--foliage-check`, `--probe-gpu`), `TestHost` took `RenderScalePreferences`, and the catalog gained the three scenes named in section 7. The harness has none of the standalone modes and refuses unknown arguments; the `--checks` path it repeats is unchanged by those edits. Nothing under `Horizon.Testing`, `Horizon.Tests` or the engine was edited by this work; `git status` shows only the other agents' pending changes.

Filter against the C# facts. An unfiltered `dotnet test --no-build --list-tests` of the same build (listing only, nothing executed; `target\compare-2d\validate\all-tests.txt`) lists 6813 tests in 622 classes; the filter selects 232 (3.4 %) in 27 classes. Checked:

- Every selected class is wholly selected except one: `RenderPipeline2DTests` has 23 rows and 22 are selected; the one left out is `Choose_renderer_overload_respects_FollowWindow_and_Renderer3D_depth_protection`, intended (it constructs a `Renderer3D`). Two other classes look partial by string comparison (`GameSceneCatalogTests` 5 of 8, `SettingRowAllocationTests` 2 of 3) only because the runner's saved list shows a theory argument ending in a mis-decoded three-dot character; the test lists agree in number. The name is cosmetic, the selection is whole.
- No selected test name matches the 3D words (0 hits), and none of the eight `RenderPipeline2DTests` methods is a ray test.
- The eight method entries select 22 rows (`Choose_selects_expected_real_rendering_path` 12, `Path_capabilities_match_buffers_and_passes` 4, the other six one each) and nothing more.

Selection differences, justified. 595 classes are not selected. Whole-folder reasons: 3D, ray tracing, voxel, foliage, weather, Bepu physics and the GPU-pass tests (`Rendering` 48 classes, `Foliage` 33, `Weather` 15, `Graphics` 25, `Shaders` 15, `Bridge` 11, `Physics`, exploration and first-person), and the platform tests (32 files, 12 of them name a device or window). The one that matters for "2D/UI-only": **120 classes under `Horizon.Tests.UI` and a number under `Core`, `Terminal`, `Input`, `Content`, `Audio` and `Scripting` are 2D or UI tests that are not selected.** They were left out because the first filter was built by reading file by file and kept to what had been read; it is conservative, not complete. A file search for 3D words over the unselected folders finds 146 of 150 files in `UI`, 2 of 2 in `Terminal`, 4 of 4 in `Input`, 43 of 44 in `Core`, 5 of 5 in `Content`, 3 of 3 in `Audio` and 52 of 52 in `Scripting` with none; the ones with a word are `UI\AppleSpringsAndSheetsTests` (`Skinned`), `UI\GraphicsMenuTests` (FSR, DLSS), `UI\SubpixelTextAlphaTests` (`Foliage`), `UI\UIPreferenceTests` (FSR) and `Core\HotPathTests` (voxel, path tracing). A word match is not a proof of 3D (the first four are likely UI strings) nor its absence a proof that a test needs no device or window. Widening is not done in this tranche. If it is wanted, the runner needs an exclusion list (`FullyQualifiedName!~`) so that `Horizon.Tests.UI` can be taken whole minus those files, and a second run to see whether any of them needs a device.

Fixes made to the runner in this tranche: `-MaxCpu` (MSBuild process bound, default 4) on every dotnet build, discovery and test command; `-BuildOnly` (build and stop, with `build-only.json`); the plan line for the C# build now shows the bound. No failure was found in the runner itself during this tranche.

## 13. Broader C# reference execution and the 14 overlay checks (2026-12-20)

Scope: C# reference only, 2D/UI, scripting, text and editor, input, core, timing, audio and content, terminal, layout and the 2D physics tests. No Rust, no 3D, no ray or path tracing, no Hex, no performance claim. Everything below is a functional result; none of it is a timing.

### Selection: tests-reviewed.csv replaces the class list

The old `CSharpTests` key of `matrix.psd1` is gone. Which classes run is now decided class by class in `scripts\compare-2d\tests-reviewed.csv` (columns class, tests, decision, area, reason), one row for each of the 622 classes of `Horizon.Tests`. Decisions: `include` 225 classes, `methods` 1 (RenderPipeline2DTests, eight methods listed in `CSharpTestMethods`), `exclude` 396. The filter is each included class as `FullyQualifiedName~<class>.` (trailing dot, so `FooTests` never selects `FooTestsExtra`) plus the eight method entries. The discovery gate lists the whole project once (6813 tests) and fails on: a class nobody reviewed, a reviewed class that is gone or whose test count changed, a selected class that is not marked include, a marked class that was not selected, an empty selection, a name with a 3D word (`TestNames3D`), and a class with no test.

Included, by area (classes / test rows in the review file): UI 143 / 1339, Scripting 31 / 382, Core 30 / 257, Input 4 / 45, Audio 3 / 45, root namespace 3 / 19, Gameplay2D 3 / 22, Content 4 / 29, Terminal 2 / 4, and from Rendering only `Pass2Rendering2DTests`, `TileMapRoomsTests` and the eight `RenderPipeline2DTests` methods. Layout, text editor, input, timing and 2D physics tests are inside those areas (UI layout and editor classes, `Core.LoopTimingWaitTests`, `Physics2DUpgradeTests`, `Engine2DCoreTests` and so on).

Excluded, with the reason in the file:

- Whole areas outside the reviewed families: Foliage 38 classes, Gameplay 55, Graphics 44, Rendering 144 (all but the three above), Shaders 15, Weather 15, Physics 14, Platform 31, Bridge 11, HotReload 3, Navigation 1, and 8 classes of an unnamed area. These are 3D, ray or path tracing, voxel, foliage, weather, navigation, GPU pass, device or platform tests, or not reviewed as 2D.
- Inside the included areas, 17 classes by name: `HotPathTests` (voxel and path tracing symbols), `Core.Pass12HidlTileMapPhysicsTests` and `Core.Pass7CoreStartupPhysicsTests` (device or 3D transform in one class with 2D tests, unreviewed mixed), `EntityComponentQueryTests`, `EntityComponentRemovalDuringUpdateTests`, `EntityHierarchyLifecycleEdgeTests` (TransformComponent3D), `EntityTickCaptureTests` (a 3D exploration scene), `UI.GraphicsMenuTests` and `UI.UIPreferenceTests` (upscaler DLSS and FSR settings), `DebugSessionTests` (the class name exists in several files with different decisions; `DebugSessionBreakpointTests` is included), `Core.PseudoTerminalTests`, `Core.RealProgramsTests`, `Core.ShellIntegrationTests`, `Core.UnixPseudoTerminalTests` (real shells and programs), `ProcessEnvironmentTests` (rewrites the process-wide PATH while other tests run in parallel), `UI.DuskAutocompleteTests` (runs the real npm, gh and git) and `UI.TerminalTuiTests` (runs `git status` in the working directory, a user workspace).
- Nothing was switched off inside an included class: a class is in whole or out whole, except `RenderPipeline2DTests`, taken by method because one method builds a `Renderer3D`.

### Local helper programs: listed, recorded, not a failure

The runner watches the process tree of `dotnet test` every 300 ms, records every child with its command line, and fails the run on any child that is not the test host family (`TestHostProcessNames`) or a listed local helper (`TestHelperProcesses` in `matrix.psd1`). The earlier broad runs failed on `python` and `wsl`. A command-line trace of the real selection (`trace.ps1`, 50 ms polling, parent chain and command line) showed exactly what ran:

- `python`: `C:\Python315\python.EXE` on a script the test itself writes to the temp folder and removes (`hex-resolve-*.py`, `hex-call-error-*.py`, `hex-type-error-*.py`, `hex-rename-prepare-*.py`, `hex-action-resolve-*.py`, `hex-range-format-*.py`, `horizon-edit-rpc-*\server.py`, `horizon-fake-language-server.py`), plus one `python -c` that writes a failing runtime fixture to stderr. These are the fake language servers of `LanguageServerTests`, `CallHierarchyErrorTests`, `RenamePreparationTests`, `TypeHierarchyTests`, `CodeActionResolutionTests`, `CompletionDocumentationTests`, `LanguageServerEditRequestTests` and `RangeFormattingTests`; each talks JSON-RPC over the pipes the test gives it, through the real `LanguageServer` class. Parent chain: python <- testhost <- dotnet test.
- `wsl`: `wsl.exe -l -q` (read-only listing of installed distributions, starts none) from the terminal profile discovery, which asks in the background; it shows only when the timing lets it run inside the test run, which is why it appeared with `Pass5TerminalTests` and `Pass6EditorAndTerminalTests` together and not alone.
- `SelectionRangeTests` has no process in its source (pure JSON mapping); an earlier `powershell` sighting from a bisect did not reproduce in the command-line trace and is treated as a misattribution. If a `powershell` appears again the run fails and says so.
- Still failing the rule by design: `git`, `gh`, `npm`, `cmd`, `powershell`, a shell, or any program not listed.

Python is installed on this host; a host without it makes those language-server tests fail on the `IsAvailable` assertion, which is host evidence, not an engine difference. The watch is evidence, not proof: it polls, so a child that lives under 300 ms can be missed. Short children are caught by the trace helper only at 50 ms.

### Result

Command (from `horizon\horizon\rust`, test binary relocated to C: because D: was nearly full; the binary is the one built at 13:43:15 with 0 source files newer):

```
$h = "$env:LOCALAPPDATA\HorizonReferencePhase1"
powershell -Command "& .\scripts\compare-2d.ps1 -Stage Discover,Tests -Execute -OutputRoot '$h\runner' -AllowExternalOutputRoot -TestArtifactsPath '$h\relocated\csharp-tests-20261220-1250' -TestTimeoutSec 3000 -MaxCpu 4"
```

| Item | Value |
| --- | --- |
| Run | `runner\runs\20261220-125214` under `C:\Users\bogdan\AppData\Local\HorizonReferencePhase1` |
| SDK, host | `dotnet` 11.0.100; AMD Ryzen 5 5600X, RTX 3060 32.0.16.2114; C# git head `b836fc4d`, 889 changed paths (other agents' work, built as it stands) |
| Discovery | 2177 of 6813 tests selected, 226 classes (225 + RenderPipeline2DTests by method), 0 problems |
| Execution | exit 0, 2224 executed, 2224 passed, 0 failed, 0 skipped, 0 not executed, 25.4 s (not a timing) |
| Children seen | conhost, dotnet, testhost, and `python` (19 processes seen, listed helper); `wsl` did not appear in this run |
| Evidence | `tests\tests-2d.trx`, `tests-discovered.txt`, `tests-all.txt`, `results.json`, `summary.md`, `tests-run\stdout.log` in the run folder; trace logs `trace\trace225.children.txt`, `trace27.children.txt` |

Failures as reference behavior: none. All 2224 passed, so there is no C# failure to copy.

Reconciliation, 2177 discovered rows against 2224 executed (+47): the same 1540 methods are in both lists, none missing on either side. Of 780 discovered rows that carry arguments, 829 results carry arguments. Exactly two theories take their data at run time, so `--list-tests` shows them once and the run executes every row: `UIPropertyHelpTests.Every_property_a_layout_can_set_says_what_it_does` 1 listed, 40 run (+39) and `UIStyleTests.Everything_with_art_of_its_own_says_which_in_a_layout` 1 listed, 9 run (+8). 39 + 8 = 47. Classes: 225 included in the file plus `RenderPipeline2DTests` (by method) is 226; the earlier 216 / 215 / 2059 / 2106 figures were the same selection before the python and wsl helper classes were reviewed back in (10 classes, 118 rows); the first 232-test run (section 12) is kept untouched in `runs\20261220-114145`.

### The 14 overlay checks (headed), under the shared desktop mutex

The overlay program is the one built in section 12 (`target\compare-2d\csharp\bin\Horizon.Testing.Checks2D\release\Horizon.Testing.exe`, used read only through `-CSharpExe`; the runner now honors `-CSharpExe` for it). Before a headed run the runner takes the Windows mutex `Local\HorizonPhase1LiveDesktop` (`-LiveDesktopWaitSec`, default 900; an abandoned mutex counts as acquired; a timeout is a `live-desktop` failure, not a result) and releases it in `finally`; it was held for the run and free after it. The tests and discovery are not headed and never take it. TEMP and TMP were pointed at C:, and the output root is on C:.

```
$env:TEMP = $env:TMP = "$h\tmp-checks"
.\scripts\compare-2d.ps1 -Stage Checks -Side CSharp -Execute -CSharpExe "<rust>\target\compare-2d\csharp\bin\Horizon.Testing.Checks2D\release\Horizon.Testing.exe" -OutputRoot "$h\runner" -AllowExternalOutputRoot -CheckRunTimeoutSec 1500
```

Result, run `runner\runs\20261220-125356`: exit 0, 14 scenes, 859 checks, 0 failed, 0 skipped, 0 report problems; report.json (the original `CheckReport`) and the printed lines agree. The 14: check-tilemap, check-physics, check-ui, check-ui-layout, check-ui-controls, check-ui-navigation, check-ui-skins, check-ui-parts, check-ui-text, check-ui-apple, check-surface, check-render-scale, check-render-scale-quality, check-crt-resolution. Not run, as marked n/a: `check-render-pipeline-2d` (names PathTracedLighting2D), `check-geometry-visibility` and `check-environment-probe` (3D). The run therefore reads INCOMPLETE by design, not failed. The program opens its own 1600x900 window; no key or mouse was injected, nothing was driven. One side effect on D: the engine wrote `debug.log` (28 KB) beside the exe (its working folder); a copy is kept as `runs\20261220-125356\engine-debug.log`. No wall time is a measurement; the run had other work on the machine.

### Output root and storage (new options)

`-OutputRoot` (also from `HORIZON_COMPARE_OUTPUT_ROOT`) may be outside `<rust>\target` when `-AllowExternalOutputRoot` is given; it is refused if it is a drive root or inside or a parent of the C# or Rust trees. `-TestArtifactsPath <dir>` runs the tests and discovery with `--no-build --no-restore` against an existing build, so no large tree is built again. `-MaxCpu N` bounds MSBuild. `-BuildOnly` builds and stops. Because D: ran short, the test build was copied to `C:\Users\bogdan\AppData\Local\HorizonReferencePhase1\relocated\csharp-tests-20261220-1250` (2276 files, SHA-256 equal for each, discovery re-run clean from the copy) and the original was removed; section 12 names the old D: path, which no longer exists. Future C# comparisons should keep every large output on C:.

### Reference discrepancies to act on, and the safe commands

1. Nothing in the 2224 tests or the 859 overlay checks failed, so there is no test-level C# behavior that the Rust port can be said to differ from yet; the next evidence is the Rust side of the same list. Rust-only: `check-particles` and `render-scale`. C#-only (not run, 3D): `check-geometry-visibility`, `check-environment-probe`; not run, path tracing: `check-render-pipeline-2d`.
2. The C# behavior not covered here: the four real-shell and real-program classes (`PseudoTerminalTests`, `RealProgramsTests`, `ShellIntegrationTests`, `UnixPseudoTerminalTests`), `DuskAutocompleteTests` and `TerminalTuiTests`. A Rust equivalent has to be tested on its own terms.
3. Reproduce the C# side: the two commands above (each safe: tests are headless, the overlay opens one owned window under the mutex).
4. Timings plan, held until the quiet window the lead announces: take no timing from a functional run. Use `-Stage Timing,Capture -Execute` on a prebuilt pair with `-DurationSec 20 -Repetitions 3`, `-OutputRoot` on C:, nothing else running, the mutex held, then `-Stage Resize -DriveWindows` on the run's own windows only. Keep the 14:36 to 14:39 style reserved intervals of the lead clear.

## 14. C# reference captures, text and icon sizes, check crosswalk and the paired-timing prebuild (2026-12-20)

Scope: C# reference and comparison tooling only. No Rust was built or launched, no timing was taken, no C# source, asset or sample was changed. The four captures were taken under the shared desktop mutex with the engine's own screenshot (no input injected outside the app). All outputs are on C: under `C:\Users\bogdan\AppData\Local\HorizonReferencePhase1`.

### C# reference captures (Release, built from current sources into `runner\csharp`)

The four sample projects were built with `-Stage Capture -Side CSharp -Build -BuildOnly` (127 s the first time, 32 s, 12 s and 8 s for the rest, 0 errors); nothing was built on D. The "desktop notes" app of the Rust owner is the C# `HelloDesktopApp` (its scene is `NotesScene`, its screen the Tasks list).

| Sample | Capture (size) | Run | SHA-256 | How taken |
| --- | --- | --- | --- | --- |
| acrylic-bank | 1360x860 | `runner\runs\20261220-131134` | 8A24DE56...96FB | `-Bound QuitFlag -CaptureAtSec 6` (Game mode, continuous frames) |
| sales-dashboard | 1440x900 | `runner\runs\20261220-131134` | 1A845DA0...B0EB | same |
| system-monitor | 1180x760 | `runner\runs\20261220-130800` | F7850757...B05A | Application mode, it animates so a frame comes at 6 s |
| hello-desktop-app | 960x640 | `runner\runs\20261220-131205` | 8592CBAD...1C36 | `-CaptureAtSec 0.15` (the one frame an idle Application run draws) |

Stable copies and `SHA256.txt`: `reference-captures\csharp-*.png`. A finding for any paired run: an event-driven (Application mode) app that is idle draws no frame after start, and the engine's screenshot clock only advances on drawn frames, so `-CaptureAtSec 6` writes nothing for bank, dashboard and notes (three `capture-missing` failures, kept in runs `130800` and `131027`; a scripted key tap did not wake them). Use `--quit-after` (Game mode) or an early `-CaptureAtSec`, and use the same on the Rust side so the two pictures are of the same state. `--backdrop none` is used on all; the title bar frame and caption buttons are the engine's own.

### Text and icon sizes (what the Rust owner needs)

Data: `scripts\compare-2d\reference-metrics.csv`; tool: `scripts\compare-2d\tools\measure.py` (Inter ink width of a text region of a capture, solved for the pixel size). Result: a C# label is drawn at about **80 pixels x text_scale** at 100 percent display scale (78 to 85 over nine measurements in the four apps, independent of window size): 0.12 = 9.6 px, 0.13 = 10.4, 0.14 = 11.2, 0.15 = 12, 0.17 = 13.6, 0.19 = 15.2, 0.21 = 16.8, 0.24 = 19.2, 0.45 = 36. Icons in the captures are small: about 11 to 13 px ink in nav rows, status bars and button labels, about 17 px for the title bar icon and the badge and tab icons, caption glyphs 12 px.

Against the Rust source (`crates\horizon-ui\src\layout_script.rs` `text_px`, `layout_script\kinds.rs` `scaled`): with a skin on the UI the size is 96 x scale (12.5 px at 0.13, about 20 percent over C#); with no skin on the UI it is `base x scale / 0.4` (4.5 px at 0.13 with base 14, under half of C#), and the function's own comment says layouts written for the flat skin (`text_scale: 0.13`) need the skin on the UI before the layout is loaded. That second path matches "tiny captions" and the first path would make text bigger than C#, never smaller. Which path the three apps take is not decided by reading; the discriminating step is one Rust capture of each at the same window sizes (acrylic-bank 1360x860, sales-dashboard 1440x900, system-monitor 1180x760) and the same `measure.py` run. Layout sizes (rail width clamp 195 to 235, KPI card 118 or 108 high, 34 px form fields, 96 px monitor cards and so on) are in the CSV with their source lines. Missing glyphs: `check-ui-text` has no icon or symbol assertion in Rust (T1 and T2 below).

### Crosswalk of the 14 C# check reports against the Rust gallery report

Inputs: the C# overlay run `runner\runs\20261220-125356\checks-csharp` (859 assertions, the names are the `[title] pass: name` lines of its `stdout.log`, which the report.json does not keep) and the newest complete Rust gallery run `HorizonNativePhase1\gallery-evidence\default2\all\report.json` (16 scenes, 1317 passes, 0 failed, 3 skipped (the allocation ones), exit 0, default build; the two allocation scenes are also in `allocation2\check-ui-apple` and `check-ui-parts`; there is no `allocation2\all`). Rust has `check-particles` and C# has no counterpart in the 14; the three C# scenes outside the 14 are not compared.

Counts are not a claim: C# / Rust assertions are tilemap 20 / 23, physics 10 / 20, ui 13 / 15, ui-layout 34 / 38, ui-controls 27 / 25, ui-navigation 41 / 36, ui-skins 267 / 268, ui-parts 54 / 65 (2 skipped), ui-text 33 / 33, ui-apple 11 / 15 (1 skipped), surface 68 / 57, render-scale 166 / 317, render-scale-quality 49 / 110, crt-resolution 66 / 243. The tool `scripts\compare-2d\tools\crosswalk.py` pairs each C# name with its closest Rust pass label by words (a candidate, not a verdict; `crosswalk.json` has all of it). Words match well for ui, layout, controls and navigation (ports with the same names) and badly for the others, so the other scenes were read by hand. What was read and confirmed against source is in `scripts\compare-2d\check-crosswalk-findings.csv` (id, check, C# expectation, status, Rust evidence, source line). In short:

- Uncovered C# expectations, confirmed in source: `check-ui-navigation` list scrolling, wheel, row click, divider and spacer geometry, focus handed back after a dialog, and leaving the list past the last row (N1 to N6); `check-ui-text` icons and `$(name)` symbols (T1, T2, the missing-glyph risk), `[size=2]` tags, backslash and empty-paragraph markdown, scroll and selection draw stability (T3 to T6); `check-ui-parts` NaN and overflow in readouts, segment colour cycling, the opening-screen removal (P1, P3); `check-render-scale` and its quality scene FSR 1 and GSR 1 against `SpatialReference` (R1, R3: Rust lists `Fsr1` and `Gsr1` in the picker enum but nothing implements or checks them).
- Weaker in Rust: the navigation "first item chosen" check passes when the list has no cursor (N7).
- Not covered in the default Rust build: the two readout and overlay allocation checks and the spring allocation count are skips until `--features allocation-counts` (P2, A1); C# counts them as held.
- Different kind of check: render scale. C# compares the GPU result with a CPU reference (at most 2 or 3 of 255 apart); Rust asserts what was submitted plus analytic stripe contrast (R2).
- Tolerance and property differences: physics jump, fluid count and "level in its basin" against "settles inside" (C1).
- Plausible but not decided by labels: tilemap group properties, malformed-map rejection, tile-set properties (K1); surface edge answers (S1). Read the source before calling them gaps.
- Rust-only coverage worth keeping, not a discrepancy: Vim and Helix modes, prediction text, Escape cancelling proxy and tab drags, concentric corners, stripe contrast, polygon points.

No semantic collision (two checks that assert the opposite) was found; the navigation list check that looks opposed ("down walks the rows rather than leaving the list") is consistent with the C# one, which only leaves at the last row.

### Prebuild and paired-timing plan (nothing here was run)

The runner now takes `-RustTargetDir` and `-RustAllocTargetDir` so it uses the build made on C: and does not rebuild (`HorizonNativePhase1\release\examples` is empty today, so nothing is built yet). C# is already built in `runner\csharp` (Release) for the four samples; no C# rebuild is needed unless sources change (the runner reports the count of newer sources).

```
# Rust prebuild, from horizon\horizon\rust, in the lead's environment
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '3'; $env:CARGO_INCREMENTAL = '0'; $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release --offline --locked --example hello_desktop_app --example acrylic_bank --example sales_dashboard --example system_monitor --example gallery2d

# only if the allocation pass is wanted: its own folder, the feature changes every crate
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1-alloc'
cargo build --release --offline --locked --features allocation-counts --example gallery2d
```

Run (after the build, in a coordinated quiet window, mutex taken by the runner; `$h = "$env:LOCALAPPDATA\HorizonReferencePhase1"`):

```
# pictures first, in game mode on both sides, then the early frame of the notes app
.\scripts\compare-2d.ps1 -Sample acrylic-bank,sales-dashboard,system-monitor -Stage Capture -Execute -Bound QuitFlag -CaptureAtSec 6 -DurationSec 12 -Repetitions 1 -OutputRoot "$h\runner" -AllowExternalOutputRoot -RustTargetDir 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
.\scripts\compare-2d.ps1 -Sample hello-desktop-app -Stage Capture -Execute -CaptureAtSec 0.15 -DurationSec 6 -Repetitions 1 -OutputRoot "$h\runner" -AllowExternalOutputRoot -RustTargetDir 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'

# paired timing, 3 repetitions of 20 s, interleaved, Rust GPU line apart from C#
.\scripts\compare-2d.ps1 -Sample hello-desktop-app,acrylic-bank,sales-dashboard,system-monitor -Stage Timing -Execute -Repetitions 3 -DurationSec 20 -GpuDiagnostics -OutputRoot "$h\runner" -AllowExternalOutputRoot -RustTargetDir 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
```

Features and caveats: no cargo feature is needed for timing or capture (`HORIZON_GPU_DIAGNOSTICS=1` is an environment variable the runner sets); `allocation-counts` only for the two allocation checks. The samples are Application mode, so their Render turns per second are idle redraw demand, not throughput (matrix notes); a Game-mode figure needs `-Bound QuitFlag` on both sides, which changes what is measured and must be said in the report. Each run holds the mutex while it is headed, so another agent's headed work and a timing run never overlap; a timing run must also be inside a window the lead has reserved. Pairs stay `candidate` until the pictures of both sides are compared by a person.


### Follow-up to section 14, native gallery and desktop scope

The section 14 crosswalk records the earlier revision. The navigation list and focus assertions now run in the native gallery. The text scene includes the Codicon and markup checks, a retained Hack and Codicon capture, and actual canvas geometry matching. The spatial checks use the C# Pattern fixture, independent CPU ports and RGBA8 GPU readback. See [reference.md](reference.md#focused-gallery-readbacks-windows-x86_64-seed-24301) for thresholds, revisions and local evidence.

The desktop functional workflow uses `scripts/verify-desktop.ps1 -Execute -FirstFrames` for four C# image pairs. Omitting `-FirstFrames` runs the interactive workflows as well. These are functional checks. Their debug session and UI readback cadence do not supply throughput comparisons.

## 15. Paired C# vs Rust 2D desktop comparison (2026-12-20)

Correctness-only comparison of the four 2D desktop samples (`HelloDesktopApp` / `hello_desktop_app`, `AcrylicBank` / `acrylic_bank`, `SalesDashboard` / `sales_dashboard`, `SystemMonitor` / `system_monitor`). No sample sources or engine code were edited, no performance/timing runs were taken, no Git operations were run, and no existing binaries were rebuilt or overwritten. Free memory at start: 12.66 GiB physical, 10.46 GiB virtual; free disk on `C:`: 61.76 GiB.

### Preserved isolated binaries and baseline origin

All runs executed against fresh isolated copies under `C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\binaries\` (manifest with origin, dates, byte lengths, and SHA-256 hashes at `binaries\manifest.json`).

- **Rust baseline**: exact Release executables from the 19/19 (232 assertions, 19 RTX 3060 `Dx12`, 19 `WM_CLOSE` exit 0) report `C:\Users\bogdan\AppData\Local\HorizonGames\desktop-scoped\desktop-20261220-164838-9d22c9fc414144348f15ee6c3addf8cb.json`, copied with adjacent `.pdb` and `.d` files from `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\release\examples\`:
  - `hello_desktop_app.exe` (`2026-12-20T16:38:21.4076694Z`, SHA-256 `EA0B1CC66C376E53465311594FEBC50F960DA6F588343DA7186C80FF98703899`)
  - `acrylic_bank.exe` (`2026-12-20T16:38:24.2332027Z`, SHA-256 `BD9D4927CBEC438B8023C910287790E55ED6540D77D88D132715C02E6E0906E9`)
  - `sales_dashboard.exe` (`2026-12-20T16:38:10.1558804Z`, SHA-256 `F8E03FE5037089B09768583C112B7A4D693708F28187BFBD400736F20E0870B5`)
  - `system_monitor.exe` (`2026-12-20T16:38:09.7314753Z`, SHA-256 `67046067A15EBE3508D6107EE59890C9A83EFEA53593A7C6ADAFD7D6C65BB056`)
- **C# baseline**: Release `.NET 11.0.100` builds copied with full adjacent DLL/Assets/shaders directories from `C:\Users\bogdan\AppData\Local\HorizonReferencePhase1\runner\csharp\bin\*\release\` (0 newer files in `Horizon`, `Horizon.UI`, `Horizon.Platform.Desktop`, `Horizon.HIDL`, or any of the four sample directories against `Horizon.dll` built `2026-12-20T13:06:23.1961544Z`):
  - `HelloDesktopApp.exe` (`2026-12-20T13:06:56.8295073Z`, SHA-256 `BC5FCDFDFEA0EF8E589642A8E552BA7625135B90496C1E6AFE97F8B9A0CAFECE`, `dll` `0160F08E...7DB2B`)
  - `AcrylicBank.exe` (`2026-12-20T13:07:28.6399741Z`, SHA-256 `93E4340B0A75E519EE071AB6FD2ED1F8E33D4EB78AC04C1694235B66F73FCE2A`, `dll` `B3372A16...D0CE`)
  - `SalesDashboard.exe` (`2026-12-20T13:07:42.2246783Z`, SHA-256 `2A94E4A3B8714C8C7FAC044271605FFE92B6E7C1FDCCE31DD0E7577FC7228652`, `dll` `5CEA16D0...85AF`)
  - `SystemMonitor.exe` (`2026-12-20T13:07:51.1959915Z`, SHA-256 `5E9748E93624E9521447A94C5C2F2F14C59A2F4560608A4D8502A3337BD8A276`, `dll` `B3681CA8...F271`)

### Adapter identities and actual backends

- **Host**: `AMD Ryzen 5 5600X 6-Core Processor`, `NVIDIA GeForce RTX 3060` (driver `32.0.16.2114` / `621.14`).
- **Rust (explicit DX12)**: launched with `WGPU_BACKEND=dx12` and `HORIZON_GPU_TEST=1`; every run announced `HORIZON_GPU_DEVICE name="NVIDIA GeForce RTX 3060" backend=Dx12 type=DiscreteGpu`. No claim is made about Rust's default backend or Vulkan from these explicit DX12 runs.
- **C# (.NET 11 reference)**: every run announced `[Graphics] Vulkan 1.4 on NVIDIA GeForce RTX 3060 (driver 621.14).` (no explicit backend override).

### Runner audit and hardening

Auditing `scripts/compare-2d.ps1` before execution found four gaps fixed in place (within `scripts/compare-2d.ps1` and new helper `scripts/compare-2d/desktop-pair.ps1`):

1. **Missing per-child profile/app-data isolation**: `compare-2d.ps1` previously did not isolate `APPDATA`, `LOCALAPPDATA`, `USERPROFILE`, `HOME`, `TEMP`, or `TMP`, and ran C# from the shared binary folder. Without this, C# writes shader cache to the user's real `LOCALAPPDATA\Horizon\<Sample>\Shaders` and `hello_desktop_app` writes `tasks.txt` to real `LOCALAPPDATA`. Fixed: every child gets fresh `state\Roaming`, `state\Local`, `state\Profile` and per-run `cwd` (C# samples call `Directory.SetCurrentDirectory(AppContext.BaseDirectory)`, isolated here via the copied release dirs).
2. **Missing backend selection and adapter parsing**: added `-RustBackend` (`inherit|default|dx12|vulkan`), `-DesktopTrace`, `HORIZON_GPU_TEST=1`, `WGPU_BACKEND` management, validation against `HORIZON_GPU_DEVICE`, and parsing/reporting of both Rust `HORIZON_GPU_DEVICE` and C# `[Graphics] Vulkan ...` lines in `results.json` and `summary.md`.
3. **Missing preserved-binary overrides**: added `-RustSampleDir` and `-CSharpSampleBinRoot` so prebuilt isolated copies run directly without rebuilding or touching original directories.
4. **Missing pre-build memory guard**: `-Build` now checks free physical and virtual memory and defers if either is below 4.0 GiB.
5. **Added `scripts/compare-2d/desktop-pair.ps1`**: paired live-window correctness driver serialized under `Local\HorizonPhase1LiveDesktop` (bounded wait, released in `finally`), using only programmatic owned-HWND messages (`WM_MOUSEMOVE`, `WM_LBUTTONDOWN/UP`, `WM_KEYDOWN/UP`, `SetWindowPos`, `WM_CLOSE`, `PrintWindow` flag `3`) with PID ownership re-checked before every call, no `SendInput`, no global input, no clipboard, no unrelated captures. Reuses `images.ps1` (`Compare-ImagePair`) for unmasked BGR pixel diffs and side-by-side PNGs.

### Commands executed

```powershell
$base = 'C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602'
# 1. Paired Game-mode (--backdrop none --quit-after 8, shot @4) captures for Bank, Sales, Monitor
& 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\scripts\compare-2d.ps1' `
  -Sample @('acrylic-bank','sales-dashboard','system-monitor') -Stage Capture -Bound QuitFlag `
  -CaptureAtSec 4 -DurationSec 8 -Repetitions 1 -RustBackend dx12 -DesktopTrace `
  -RustSampleDir "$base\binaries\rust" -CSharpSampleBinRoot "$base\binaries\csharp" `
  -OutputRoot "$base\runner" -AllowExternalOutputRoot -LiveDesktopWaitSec 60 -Execute

# 2. Paired Hello Desktop first frame, idle/wake, resize, and interactive scenarios (WM_CLOSE verified)
& 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\scripts\compare-2d\desktop-pair.ps1' `
  -RustSampleDir "$base\binaries\rust" -CSharpSampleBinRoot "$base\binaries\csharp" `
  -OutputDir "$base\paired-desktop" -RustBackend dx12 -MutexWaitSeconds 120
```

### Paired results (24 child launches, 24 exit 0, 25/25 stderr logs clean)

No dynamic regions were masked (`DiffIgnore` empty). High `diff%` values reflect global text-scale (`~1.2x`), theme/border styling, and locale/clock differences, not missing windows; inspect the side-by-side PNGs.

| Run / Scenario | Size | C# (Vulkan 1.4) | Rust (Dx12) | Diff % | Mean Abs | RMSE | PSNR (dB) | Side-by-side evidence (`$base\...`) |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- |
| `acrylic-bank` (`@4`, `--backdrop none --quit-after 8`) | 1360x860 | exit 0 | exit 0 | 92.974 | 17.097 | 39.173 | 16.27 | `runner\runs\20261220-165727\images\acrylic-bank\acrylic-bank-shot1-side-by-side.png` |
| `sales-dashboard` (`@4`, `--backdrop none --quit-after 8`) | 1440x900 | exit 0 | exit 0 | 86.433 | 18.741 | 40.051 | 16.08 | `runner\runs\20261220-165727\images\sales-dashboard\sales-dashboard-shot1-side-by-side.png` |
| `system-monitor` (`@4`, `--backdrop none --quit-after 8`) | 1180x760 | exit 0 | exit 0 | 51.922 | 17.484 | 41.908 | 15.68 | `runner\runs\20261220-165727\images\system-monitor\system-monitor-shot1-side-by-side.png` |
| `hello-first-frame` (`PrintWindow` initial; C# `@0.15` wrote no shot) | 960x640 | `WM_CLOSE` 0 | `WM_CLOSE` 0 | 80.299 | 10.867 | 25.024 | 20.16 | `paired-desktop\hello-first-frame\images\hello-print-side-by-side.png` |
| `hello-idle-wake` (no shot schedule, click Run job, wait 3.2 s) | 960x640 | `WM_CLOSE` 0 (0%*) | `WM_CLOSE` 0 (0.15% -> 5.50%) | 80.303 | 12.783 | 27.672 | 19.29 | `paired-desktop\hello-idle-wake\images\hello-wake-after-side-by-side.png` |
| `hello-resize` (`960x640 -> 720x480`) | 720x480 | `WM_CLOSE` 0 | `WM_CLOSE` 0 | 79.825 | 13.502 | 31.874 | 18.06 | `paired-desktop\hello-resize\images\hello-720x480-side-by-side.png` |
| `bank-resize` (`1360x860 -> 1100x700`) | 1100x700 | `WM_CLOSE` 0 | `WM_CLOSE` 0 | 91.566 | 21.170 | 45.554 | 14.96 | `paired-desktop\bank-resize\images\bank-1100x700-side-by-side.png` |
| `bank-filters` (Credits / Pending) | 1360x860 | `WM_CLOSE` 0 (0%*) | `WM_CLOSE` 0 (15.57% / 12.71%) | 92.976 | 15.247 / 13.947 | 36.940 / 35.632 | 16.78 / 17.09 | `paired-desktop\bank-filters\images\bank-credits-side-by-side.png` |
| `sales-resize` (`1440x900 -> 1100x700`) | 1100x700 | `WM_CLOSE` 0 | `WM_CLOSE` 0 | 82.623 | 18.678 | 41.390 | 15.79 | `paired-desktop\sales-resize\images\sales-1100x700-side-by-side.png` |
| `sales-tabs` (Pipeline / Regional) | 1440x900 | `WM_CLOSE` 0 (0.32% / 0%*) | `WM_CLOSE` 0 (55.22% / 77.68%) | 89.021 / 87.716 | 20.870 / 44.474 | 46.378 / 79.517 | 14.80 / 10.12 | `paired-desktop\sales-tabs\images\sales-pipeline-side-by-side.png`, `sales-regional-side-by-side.png` |
| `monitor-resize` (`1180x760 -> 900x600`) | 900x600 | `WM_CLOSE` 0 | `WM_CLOSE` 0 | 59.017 | 20.789 | 45.158 | 15.04 | `paired-desktop\monitor-resize\images\monitor-900x600-side-by-side.png` |
| `monitor-overlay` (`VK_F3`) | 1180x760 | `WM_CLOSE` 0 (0%*) | `WM_CLOSE` 0 (20.76%) | 52.999 | 17.207 | 41.763 | 15.71 | `paired-desktop\monitor-overlay\images\monitor-f3-side-by-side.png` |

\*C# uses Silk.NET/GLFW (`Horizon.Platform.Desktop/Window/DesktopWindow.cs`); posted `WM_LBUTTONDOWN/UP` and `WM_KEYDOWN` (`VK_F3`) messages sent to the unfocused HWND were not processed by GLFW (while `SetWindowPos` and `WM_CLOSE` worked on every run). That is a driver/platform constraint, not a C# app defect.

All 25 `stderr.log` files across both runs contained 0 panics, errors, fallbacks, or warnings. Machine-readable reports: `$base\runner\runs\20261220-165727\results.json`, `summary.md`, `results.csv`, and `$base\paired-desktop\paired-report.json`.

### Key visual, text, layout, and contrast defects (with actionable paths)

1. **Text scale ~20-30% larger in Rust (`layout_script.rs:952-959`)**: resolves the open question from section 14. Measuring `Annual Recurring Revenue` (`text_scale: 0.13`) with `scripts/compare-2d/tools/measure.py` gave **9.4 px** in C# (`72.3 * scale`) vs **12.4 px** in Rust (`95.4 * scale`), matching the `96 * 0.13 = 12.48 px` branch in `crates/horizon-ui/src/layout_script.rs:952-959`. Consequences across all four apps: taller buttons and table rows, fewer visible rows in `SalesDashboard` at `1100x700` (3 rows vs ~5 in C#), clipped `Counterparty` text in `AcrylicBank` at `1100x700`, and truncated tree labels in `SystemMonitor` (`tree_width` is identical in both: `(inner_width * 0.25).clamp(220.0, 280.0)` in `examples/system_monitor.rs:691` and `samples/SystemMonitor/MonitorScene.cs:358`).
2. **Low-contrast dark text on `Send Transfer` button (`AcrylicBank`)**: in Rust `acrylic_bank`, `Send Transfer` renders dark blue/black text and icon on a saturated bright blue button background (both `1360x860` and `1100x700`), whereas C# renders crisp white text/icon. Inspect primary button foreground resolution in `crates/horizon-ui/src/skin/palette.rs` and `examples/acrylic_bank.rs` (`send_btn`).
3. **Washed-out low-contrast text in `SystemMonitor` (`aero_utility`)**: `samples/SystemMonitor/Assets/uix/flat/themes/aero_utility.hor:10-12` defines dark navy `text_color` (`0.094, 0.137, 0.196`), `control_text_color` (`0.078, 0.125, 0.184`), and `dim_text_color` (`0.251, 0.337, 0.431`), yet Rust renders KPI numbers (`0.48 ms`, `212.6 MiB`, `12`), captions, `Runtime Environment`, `Window Backdrop Diagnostics`, menu items, and status bar in washed-out light gray against the white card background. Inspect `examples/system_monitor/theme.rs` and `crates/horizon-ui/src/skin/palette.rs` (theme text color application / sRGB handling).
4. **Heavy button borders & inactive styling (`AcrylicBank`, `SalesDashboard`, `HelloDesktopApp`)**: Rust draws high-contrast light-gray borders and filled backgrounds on every inactive sidebar button, filter tab, toolbar button, and `TabStripView` tab (plus `+` close/add glyphs on every tab in `SalesDashboard`, whereas C# shows clean flat borderless tabs with leading icons). Also `Solid Surface` renders bright cyan-blue in Rust while C# leaves backdrop buttons neutral and reports `Backdrop: None (Off)` in the status bar.
5. **Missing title-bar app icons & status-bar icons**: C# shows small app icons on the top-left of `AcrylicBank`, `SalesDashboard`, and `SystemMonitor` and small icons in the bottom status bar; Rust omits them (`HelloDesktopApp` renders a blue icon in Rust vs orange in C#).
6. **`HelloDesktopApp` heading alignment & row highlight**: C# centers `Tasks` horizontally and highlights row 1 in cool dark blue over a `#171b24`-ish navy background; Rust left-aligns `Tasks` (`x ≈ 20`) and highlights row 2 in flat gray over a neutral dark-gray background.
7. **`SalesDashboard` `Revenue Channel Mix` layout & badges**: C# centers channel labels with thin bars below; Rust left-aligns labels with full-width thick gray-backed bars (and vertically centers them inside the tall `Regional Targets` card). Rust pill badges (`+18.2% YoY`, `-3.1 days vs Q3`) have heavier solid fills and lower text contrast than C#'s translucent tinted pills.
8. **Documented runtime/content differences**: Rust formats numbers/dates in invariant US format and UTC (`$148,920.45`, `$4.82M`, `16:57:32 UTC`) vs host locale in C# (`$148 920,45`, `$4,82M`, `18:57:43`); `SystemMonitor` shows `Frame Time`, `Process Resident Set`, `Logical CPUs`, unseeded graph starting empty, and `Desired / WantsAlpha: n/a` (documented in `examples/system_monitor.rs`); glossy 4-stop `surface_styles` ramps are not yet rendered in Rust (`examples/system_monitor/theme.rs:7-8`); `ProgressBar` tracks/thickness differ (`AcrylicBank` white rounded outline; `SystemMonitor` thick blue `70%` bar vs thin green bar).

### Verified layout improvements in Rust on resize

- **`AcrylicBank` at `1100x700`**: Rust keeps all 6 `Recent Transactions` columns visible (including `Amount`), while C# clips `Amount` off the right edge.
- **`SalesDashboard` at `1100x700`**: Rust keeps all 7 `Active Pipeline` columns visible (`Account`..`Close Date`), while C# clips `Prob.` and `Close Date`.
- **`SystemMonitor` at `900x600`**: Rust's compact layout (`examples/system_monitor.rs:697-703`) fits both `Runtime Environment` and `Window Backdrop Diagnostics` above the status bar, while C# clips `WindowsBackdrop Diagnostics`.
- **Rust `hello-idle-wake`**: with no screenshot schedule, clicking `Run background job` woke the sleeping window with no further input (`0.149%` running -> `5.502%` completed with timestamped row and `4 tasks`).

### Remaining gaps

- **C# interactive parity under automated window messages**: because Silk.NET/GLFW ignored posted `WM_LBUTTONDOWN/UP` and `WM_KEYDOWN` messages, C# idle-wake, bank filter, sales tab, and monitor `F3` overlay states were not visually paired on the C# side in this pass. A follow-up using `HORIZON_INPUT_SCRIPT` (where supported by C#, e.g. `chord F3` / `key:`) or an opt-in C# test hook is needed to compare those interacted states directly.
- **No performance or GPU timing runs**: deferred until a dedicated quiet window per section 14.
- **Rust default/Vulkan backend**: not exercised here; all Rust results are explicit `WGPU_BACKEND=dx12`.
- **OS Acrylic/Mica materials & IME/hardware modifiers**: all runs used `--backdrop none` (except `HelloDesktopApp`); OS DWM materials and real keyboard/IME composition remain unverified.
- **HelloDesktopApp C# `@0.15` screenshot**: C# idle Application mode did not write `shot.png` at `@0.15` under `desktop-pair.ps1` (only `PrintWindow` captured the initial frame on both sides, cleanly).

## 16. Official `HORIZON_INPUT_SCRIPT` interacted C# investigation (2026-12-20)

Scope: `scripts/compare-2d/csharp-interacted.ps1` and this note only. Reused the exact preserved pinned Release binaries in `C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\binaries\` (no builds, no source patches, no global keyboard/mouse/focus/cursor APIs, no external automation, no network I/O). All headed launches held `Local\HorizonPhase1LiveDesktop` (released in `finally`) with per-child isolated `APPDATA`/`LOCALAPPDATA`/`USERPROFILE`/`HOME`/`TEMP`/`TMP`/`cwd` and verified 4 GiB memory preflight (`13.15`-`13.51 GiB` free physical, `11.00`-`12.00 GiB` free virtual).

### Empirical results (official `HORIZON_INPUT_SCRIPT` + `HORIZON_SCREENSHOT`)

All runs exited `0`, and `12/12` `stderr.log` files across `scripted-interacted-v2` and `scripted-interacted-v3` were clean (0 panics/errors/warnings). Previous `scripted-interacted` (v1) and `scripted-interacted-v2` folders are preserved untouched.

| Scenario | C# (.NET 11, Vulkan 1.4) | Rust (Dx12) | Proven state vs stale frame | Evidence (`$base\...`) |
| --- | --- | --- | --- | --- |
| `bank-filter-credits` (`Tab`x10 CS / x11 RS + `Enter`, `--backdrop none --quit-after 7.5`) | exit 0 (`self-exit`), bin `93E4340B0A75`, `run_009.png` `9FCE440BC200`, `tableDiff%=0`, `fullDiff%=0` | exit 0 (`self-exit`), bin `BD9D4927CBEC`, `run_009.png` `5A2DFC2EE8B2`, `tableDiff%=15.565` | **Rust proven**: 4 credit rows shown, `Credits` active. **C# proven unchanged** across all 10 shots (`bbox=None`). | `scripted-interacted-v2\bank-filter-credits\images\bank-credits-scripted-side-by-side.png` |
| `bank-filter-pending` (`Tab`x12 CS / x13 RS + `Enter`, `--backdrop none --quit-after 7.5`) | exit 0 (`self-exit`), bin `93E4340B0A75`, `run_009.png` `D1FB1927714C`, `tableDiff%=0`, `fullDiff%=0` | exit 0 (`self-exit`), bin `BD9D4927CBEC`, `run_009.png` `90B0075ABE3E`, `tableDiff%=26.23` | **Rust proven**: 1 pending row (`Wire Transfer - Zurich`), `Pending` active. **C# proven unchanged** (`bbox=None` on every consecutive frame `run_000..run_009`). | `scripted-interacted-v2\bank-filter-pending\images\bank-pending-scripted-side-by-side.png` |
| `hello-clear-shortcut` (`chord Ctrl+Shift+Delete`, Application mode) | exit 0 (`wm-close-clean`), bin `BC5FCDFDFEA0`, `print_after.png` `C62D6D135504`, v3 `listDiff%=0` | exit 0 (`wm-close-clean`), bin `EA0B1CC66C37`, `print_after.png` `DBBA51D970D3`, v2/v3 `listDiff%=9.677` | **v2 stale frame caught**: C# `print_before.png` at 800 ms was solid black (pre-first-present), producing a false `100%` diff. **v3 (non-black guard) proven**: C# unchanged (`3 tasks`, `Ready`); Rust cleared (`0 tasks`, `Cleared`). | `scripted-interacted-v2\hello-clear-shortcut\images\hello-clear-scripted-side-by-side.png`; `scripted-interacted-v3\scripted-report.json` |
| `hello-run-job-script` (`Tab`x2 + `Enter`, Application mode) | exit 0 (`wm-close-clean`), bin `BC5FCDFDFEA0`, `print_after.png` `C62D6D135504`, v3 `bodyDiff%=0` | n/a (covered in section 15 `hello-idle-wake`) | **v3 proven unchanged** (`3 tasks`, `Ready`; v2 had same black `print_before` false `100%`). | `scripted-interacted-v3\hello-run-job-script\csharp\` |
| `sales-tabs-script` (`Tab`, `Right`, `Enter`, `Right`, `Space`, `--backdrop none --quit-after 6.0`) | exit 0 (`self-exit`), bin `2A94E4A3B871`, `run_007.png` `3E2F563538AE`, `fullDiff%=0.302` | n/a (covered in section 15 `sales-tabs`) | **C# proven still on `Executive Overview`** (no tab switch; `0.302%` is clock/hover only). | `scripted-interacted-v2\sales-tabs-script\csharp\shots\run_007.png` |
| `monitor-f3-script` (`tap key:F3` x3, `--backdrop none --quit-after 6.0`) | exit 0 (`self-exit`), bin `5E9748E93624`, `run_007.png` `091E0F7C56DB`, `overlayCornerDiff%=0` | n/a (covered in section 15 `monitor-overlay`) | **C# proven no overlay** (no `PerformanceOverlay` exists in C# `SystemMonitor`). | `scripted-interacted-v2\monitor-f3-script\csharp\shots\run_007.png` |

Note: in `scripted-interacted` (v1), `Tab`x12 on Rust `acrylic_bank` landed on **`Debits`** (`tableDiff%=16.58`, 5 debit rows) because `menu_bar` occupies stop #1 in Rust (`bank.hor`: `menu_bar`=1, 5 nav=2..6, 3 backdrop=7..9, `all`=10, `credits`=11, `debits`=12, `pending`=13), verified via `HORIZON_DESKTOP_TRACE=1`.

### Root causes confirmed directly from C# source (no app patches made)

1. **`HORIZON_INPUT_SCRIPT` cannot enter focus in C# desktop apps (`Bank`, `Hello`)**: `Horizon/Input/InputScript.cs` supports only `tap`/`hold` (gamepad or `key:<Name>`), `chord`, and `quit` (no pointer click/move, no `text`). `InputManager.PlayScriptKeys` (`Horizon/Input/InputManager.cs:143`) routes keys via `Keyboard.Hear` -> `InputManager.Post` -> `UIKeyboard.OnInput`, and `UICompositor.Input.cs:136` explicitly requires `focus is not null` before `Tab` walks focus (`if (keyboard.WasPressed(Key.Tab) && !keyboard.Control && focus is not null && !focus.KeepsTab)`). Because `BankScene.cs` and `NotesScene.cs` start with `focus == null`, keyboard-only scripts cannot reach `filter_cred`, `filter_pend`, `add_btn`, or `sync_btn`. Also `InputEvent.KeyChange` (`Horizon/Input/InputEvent.cs:84`) sets no modifier flags on its own (though `InputManager.CurrentModifiers()` tracks `_syntheticKeys` elsewhere).
2. **`SalesDashboard` tabs are pointer-only AND do not swap pages in C#**:
   - `Horizon.UI/Components/Controls/TabStrip.cs` has **no** `TabStop`, `OnKeyDown`, or `OnTextInput`.
   - `samples/SalesDashboard/DashboardScene.cs:127-131` only sets `tabs.Selected = idx` and posts a toast (`notifications.Show(...)`) — it does **not** swap/hide cards like Rust `examples/sales_dashboard.rs` does. That is a confirmed behavioral divergence (intentional enhancement in Rust or parity gap depending on product decision).
3. **`SystemMonitor` `F3` overlay is Rust-only (intentional difference)**: searching `Horizon/` and `samples/SystemMonitor/` finds `new PerformanceOverlay` nowhere outside XML doc comments in `Horizon.UI/Diagnostics/PerformanceOverlay.cs:33-34`. C# `MonitorScene.cs` has no `F3` overlay handler; Rust `examples/system_monitor.rs` intentionally adds `PerformanceOverlay`.
4. **`HelloDesktopApp` `Ctrl+Shift+Delete` did not clear via `HORIZON_INPUT_SCRIPT`**: verified cleanly in v3 with non-black `print_before` (`listDiff%=0`, `3 tasks`, `Ready`).

### Minimal request for interacted C# reference captures (for parent decision)

No hook is needed for `Monitor F3` (no C# overlay exists). To capture interacted C# states for **`AcrylicBank` filters**, **`SalesDashboard` tabs**, and **`HelloDesktopApp`** (`add`, `run background job`, `clear`) without global OS input or bypassing real UI hit-testing:

- **Recommended minimal request**: extend C# `Horizon/Input/InputScript.cs` (and `InputManager.cs` playback) with pointer move/click (`move x y`, `click x y`) and `text <string>` commands routed through the existing `InputManager.Post(InputEvent)` queue — matching the Rust engine's script pipeline and exercising real hit-testing, focus, `TabStrip.OnSelected`, and `MenuBar` shortcuts with zero sample-code changes.
- **Note on `HelloDesktopApp` bounds**: `HelloDesktopApp/Program.cs` has no `--quit-after` flag, and `HORIZON_INPUT_SCRIPT` `quit` already exited cleanly in `v1` (while `v2`/`v3` closed via `WM_CLOSE` exit `0`).

### Reusable verification procedure (no broad rebuilds)

```powershell
# All 3 scripts parsed with 0 errors (Windows PowerShell 5.1 AST parser).
$base = 'C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602'
# 1. Re-check paired initial Game-mode frames (after updating preserved binary copies):
& 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\scripts\compare-2d.ps1' `
  -Sample @('acrylic-bank','sales-dashboard','system-monitor') -Stage Capture -Bound QuitFlag `
  -CaptureAtSec 4 -DurationSec 8 -Repetitions 1 -RustBackend dx12 -DesktopTrace `
  -RustSampleDir "$base\binaries\rust" -CSharpSampleBinRoot "$base\binaries\csharp" `
  -OutputRoot "$base\runner-recheck" -AllowExternalOutputRoot -LiveDesktopWaitSec 60 -Execute

# 2. Re-check official HORIZON_INPUT_SCRIPT interactions (includes non-black print_before guard):
& 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\scripts\compare-2d\csharp-interacted.ps1' `
  -CSharpSampleBinRoot "$base\binaries\csharp" -RustSampleDir "$base\binaries\rust" `
  -OutputDir "$base\scripted-recheck" -MutexWaitSeconds 120
```

### Verification checks and remaining gaps

- **Checks run**: PowerShell 5.1 AST parse passed with `0` errors on `scripts/compare-2d.ps1`, `scripts/compare-2d/desktop-pair.ps1`, and `scripts/compare-2d/csharp-interacted.ps1`. All `12/12` `stderr.log` files clean, all exits `0`.
- **Not run (explicitly prohibited by no-build instruction / script-only write scope)**: no `cargo test`, `cargo check --target wasm32-unknown-unknown`, or .NET rebuilds were executed because this assignment explicitly prohibited builds and source edits and pinned existing Release binaries.
- **Remaining gaps**: interacted C# captures for `AcrylicBank` filters, `SalesDashboard` tabs, and `HelloDesktopApp` remain blocked on adding pointer/text support to C# `InputScript.cs` (above); `SalesDashboard` page-swap behavior differs between Rust and C#; `SystemMonitor` `F3` overlay is Rust-only; no timing/throughput pass has been run.

## 17. Instrumented C# test copy interactive comparison (2026-12-20)

Scope: `scripts/compare-2d/csharp-injected-compare.ps1`, isolated `C:` scratch root `C:\Users\bogdan\AppData\Local\HorizonCompare2D\cs-injected-20261220-172146`, and this note. **Important label**: the C# executables in this section are **`csharp-instrumented-test-copy`** builds from a temporary `C:` source copy — **NOT** a pristine C# baseline. All repository `*.cs` files and assets remained completely unchanged; pinned Rust Release `Dx12` binaries (`binaries\rust\*.exe`) were reused with no Rust builds; `Monitor F3` remains an intentional Rust-only enhancement (not re-run).

### Minimal test-only adapter, manifest, and offline .NET 11 build

- **Input manifest**: `1493` non-private source/asset files copied from `Horizon.HIDL`, `Horizon`, `Horizon.UI`, `Horizon.Platform.Desktop`, `samples\HelloDesktopApp`, `samples\AcrylicBank`, `samples\SalesDashboard`, plus root `global.json`, `Directory.Build.props`, and `Directory.Build.targets` (excluding `bin`, `obj`, `.git`, `.vs`, `.idea`, `node_modules`, `__pycache__`, refusing reparse points/symlinks). Exact paths, byte sizes, UTC mtimes, and SHA-256 hashes recorded in `input-manifest.json`.
- **Adapter patch (`adapter-patch.json`)**: strictly confined to scratch copies of `Horizon\Input\InputScript.cs` and `Horizon\Input\InputManager.cs` (zero sample, UI, or application edits). Adds `move <x> <y>`, `click <x> <y> [right]` (3-phase staged playback across distinct simulation ticks: `PointerMove` -> `PointerDown` -> `PointerUp`), and `text <value>` routed through the existing `InputManager.Post(InputEvent)` queue with `_window?.NoteInput()` wake and `[InputScript]` logging of timestamps, normalized/pixel coordinates, viewport size, and text length.
- **Offline Release build**: built `AcrylicBank`, `SalesDashboard`, and `HelloDesktopApp` offline (`--artifacts-path`, `--disable-build-servers`, `-p:RestoreConfigFile=...\nuget.offline.config` pointing to `C:\Users\bogdan\.nuget\packages`, `-p:NuGetAudit=false`, `-maxcpucount:2`, zero downloads). Memory preflight before each build: `12.15`/`10.18`, `11.22`/`9.49`, `11.21`/`9.76` GiB (free physical / virtual). All 3 built exit `0`:
  - `AcrylicBank.exe` `9DC0CA725B91`
  - `SalesDashboard.exe` `CDAF8105C385`
  - `HelloDesktopApp.exe` `A414E78C6687`
- **Isolation & mutex**: all runs serialized under `Local\HorizonPhase1LiveDesktop` (acquired after builds, released in `finally`), fresh per-child `APPDATA`/`LOCALAPPDATA`/`USERPROFILE`/`HOME`/`TEMP`/`TMP`/`cwd`, `HORIZON_AUDIO=off`, no global input/clipboard/focus stealing, `HasNonBlackPixel` guard on `PrintWindow` captures.

### Paired interactive results (9/9 stderr logs clean, all exits 0)

| Scenario | C# instrumented (`Vulkan 1.4`, RTX 3060) | Rust pinned (`Dx12`, RTX 3060) | Visual / behavioral verdict | Evidence (`cs-injected-20261220-172146\runs\...`) |
| --- | --- | --- | --- | --- |
| `bank-filter-credits` (`click 0.382 0.241` CS / `Tab`x11+`Enter` RS) | exit 0 (`self-exit`), `tableDiff%=5.442`, `px=(520,207)` in `1360x860` | exit 0 (`self-exit`), `tableDiff%=15.565` | **Parity proven**: both highlight `Credits` blue and show the exact same 4 credit rows (`Stripe Treasury Payout`, `Meridian Treasury Yield`, `Payroll Direct Deposit`, `Global Equities Dividend`). Unmasked full diff `92.974%`, mean abs `14.528`, PSNR `17.19 dB` (global text-scale/border/locale diffs). | `bank-filter-credits\images\bank-filter-credits-injected-side-by-side.png` |
| `bank-filter-pending` (`click 0.487 0.243` CS / `Tab`x13+`Enter` RS) | exit 0 (`self-exit`), `tableDiff%=6.730`, `px=(662,209)` in `1360x860` | exit 0 (`self-exit`), `tableDiff%=26.230` | **Parity proven**: both highlight `Pending` blue and show the exact same 1 row (`Wire Transfer - Zurich`). Unmasked full diff `92.975%`, mean abs `12.572`, PSNR `17.91 dB`. | `bank-filter-pending\images\bank-filter-pending-injected-side-by-side.png` |
| `sales-tab-pipeline` (`click 0.173 0.067` CS vs prior Rust `pipeline.png`) | exit 0 (`self-exit`), `diff%=4.470`, `px=(249,60)` in `1440x900` | pinned `paired-desktop\sales-tabs\rust\shots\pipeline.png` | **Divergence proven**: C# selects `Pipeline Deals` + toast `Switched to Pipeline Deals` and **keeps all Overview cards visible** (`DashboardScene.cs:127-131`). Rust swaps to a full-height `Active Pipeline` page. Full diff `89.151%`, mean abs `20.425`, PSNR `14.85 dB`. | `sales-tab-pipeline\images\sales-tab-pipeline-injected-side-by-side.png` |
| `sales-tab-regional` (`click 0.261 0.067` CS vs prior Rust `regional.png`) | exit 0 (`self-exit`), `diff%=4.617`, `px=(376,60)` in `1440x900` | pinned `paired-desktop\sales-tabs\rust\shots\regional.png` | **Divergence proven**: C# selects `Regional Targets` + toast `Switched to Regional Targets` and **keeps all Overview cards visible**. Rust swaps to dedicated `Monthly Bookings` + `Revenue Channel Mix` page. Full diff `87.845%`, mean abs `44.590`, PSNR `10.08 dB`. | `sales-tab-regional\images\sales-tab-regional-injected-side-by-side.png` |
| `hello-add-and-job` (`click 0.200 0.199`, `text buy milk`, `Enter`, `click 0.595 0.198`) | exit 0 (`wm-close-clean`), `diff%=0.838`, 7 trace lines (`px=(192,127)`, `len=8`, `px=(571,127)` in `960x640`) | covered in sec 15 `hello-idle-wake` & 19/19 `hello-notes` | **Interactive C# proven**: `buy milk` added via `Enter`, `Run background job` woke sleeping Application-mode window cleanly with no further input, added `Finished background job #1 at 19:24:36` (local time), status `Background job completed`, `5 tasks`. | `hello-add-and-job\csharp\shots\print_after.png` |
| `hello-clear-shortcut` (`chord Ctrl+Shift+Delete`) | exit 0 (`wm-close-clean`), `diff%=0`, 0 pointer trace lines | exit 0 (`wm-close-clean`), `diff%=9.677` (`0 tasks`, `Cleared`) | **C# scripted chord gap confirmed**: `Keyboard.Hear` (`Horizon\Input\Keyboard.cs:114`) calls `InputEvent.KeyChange(key, down)` with no `Modifiers` snapshot attached (`Horizon\Input\InputEvent.cs:84`), so `Ctrl+Shift+Delete` via `HORIZON_INPUT_SCRIPT` does not trigger C#'s menu shortcut. Full diff `80.299%`, mean abs `8.758`, PSNR `21.56 dB`. | `hello-clear-shortcut\images\hello-clear-shortcut-injected-side-by-side.png` |

### Remaining limitations and intentional differences

- **Instrumented C# copy disclaimer**: all C# captures in section 17 come from the scratch copy with the 2-file `InputScript.cs`/`InputManager.cs` playback adapter; untouched UI/sample code and Vulkan 1.4 renderer ran identically.
- **No Rust builds / no timing**: pinned Rust `Dx12` Release binaries from section 15 were reused; no performance/timing figures were taken.
- **Intentional differences**: `SystemMonitor` `F3` performance overlay is Rust-only; Rust formats numbers/timestamps in invariant US/UTC vs host locale in C#; `SalesDashboard` tab-switching swaps pages in Rust vs toast-only in C# (`DashboardScene.cs:127-131`).
- **Open parity/tooling gaps**: (1) visual defects from section 15 remain with their respective owners (`layout_script.rs:952-959` text scale `96 * scale`, `Send Transfer` contrast, `SystemMonitor` `aero_utility` washed-out text contrast, heavy inactive button borders, `HelloDesktopApp` `Tasks` alignment, missing title-bar/status icons, `SalesDashboard` `Revenue Channel Mix` layout); (2) C# `InputEvent.KeyChange` in `HORIZON_INPUT_SCRIPT` chords lacks modifier snapshot flags (explaining `hello-clear-shortcut` `0%` on C#).
- **Wasm / native Cargo tests**: not run (this assignment explicitly prohibited Rust builds).

### Reproducible command

```powershell
$stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
& 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust\scripts\compare-2d\csharp-injected-compare.ps1' `
  -CSharpCheckoutRoot 'D:\Dev\bogdan\repos\bogzxo\horizon\horizon' `
  -RustSampleDir 'C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\binaries\rust' `
  -OutputDir "C:\Users\bogdan\AppData\Local\HorizonCompare2D\cs-injected-$stamp" `
  -MutexWaitSeconds 120
```
