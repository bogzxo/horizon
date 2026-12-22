# Native desktop productivity samples

Windows 11 x86_64, 2026-12-20, SAST. Live checks of the four desktop productivity samples (`hello_desktop_app`, `acrylic_bank`, `sales_dashboard`, `system_monitor`) through their own windows, with real input and real surface readbacks. This is a correctness run. Nothing here is a timing measurement, and no frame statistic was read.

## What counts as evidence

- The engine's own capture writes a GPU readback of the presented surface (RGBA8, opaque) on a fixed cadence for the whole run (`HORIZON_SCREENSHOT=run.png@1+Nx0.5`). The script stores the actual readbacks. First-frame checks compare their dimensions and text runs against C# reference captures. Interaction checks compare frames from the same process.
- Each scenario is one fresh process in a unique run folder. `APPDATA` and `LOCALAPPDATA` point inside that folder, so no saved state of the user is read or written. The sample's own `tasks.txt` is checked under that folder.
- Every step is stamped at both start and completion so delayed mouse releases precede the after-shot. A check compares the last readback before one stamp with the first readback at least 0.9 s after another stamp, in a named region.
- Stale and mock guards: the script refuses a binary older than its source, requires every readback to be written after the process started, requires frames to be opaque, not a flat fill, with edges, requires the window title of the started process, and requires the file the sample wrote to be newer than the run start.
- Pictures are kept for review under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\desktop-runs\<stamp>-<id>\<scenario>\shots`. The first-frame baselines of this pass are in the `20261220-1258*` folders.

## Driver, and what it will not do

`scripts/verify-desktop.ps1` with `scripts/verify-desktop/{driver,images,runner,scenarios}.ps1` (Windows PowerShell 5.1, ASCII).

- It acts only on windows of processes the run started, and their descendants (ownership is re-checked before every call).
- Mouse, unmodified keys, resize and close are posted as window messages to that window handle. There is no `SendInput`, no cursor movement, no foreground change, no global hook.
- Text and shortcut chords (`Ctrl+S`, `Ctrl+Shift+Delete`, `Shift+Tab`, `F3`) are played by the engine's own input script inside the child (`HORIZON_INPUT_SCRIPT`). winit reads the modifier state from the keyboard hardware, so a posted `Ctrl+S` carries no Ctrl. The input script reaches the same `InputState` events as a person would.
- The execution phase holds the named mutex `Local\HorizonPhase1LiveDesktop` (abandoned counts as acquired, bounded wait, exit 4 on contention). `-QuietFrom/-QuietUntil` keep a run out of a reserved interval.
- Exit codes: 0 pass, 1 a check failed, 2 usage or missing or stale binary, 3 skipped (dry run, quiet interval), 4 desktop slot taken.

Repro:

```powershell
$env:CARGO_TARGET_DIR = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1'
.\scripts\verify-desktop.ps1 -DryRun                       # lists scenarios, launches nothing
.\scripts\verify-desktop.ps1 -Build -Execute               # builds the four examples, runs every scenario
.\scripts\verify-desktop.ps1 -Execute -Scenario bank-transactions
```

## Platform constraints

- Typed strings enter through the engine script as UTF-8 text. The driver does not synthesize WM_CHAR. OS keyboard layout, IME composition and hardware modifier handling remain unverified.
- Posted `WM_CLOSE` closes an idle event-driven window (checked in `hello-idle-close`). One earlier run, while other agents were compiling, did not exit within 6 s after three `PrintWindow` calls and was stopped by the runner. It did not repeat in five later runs. The wait is now 10 s and every scenario has an explicit close check, so a repeat shows as a failure and not as a note.
- `PrintWindow` returns the compositor's view of the window. It was drawn and correct for `hello_desktop_app`. It is used only where no readback schedule may run (the idle-wake check), since a scheduled readback forces a frame by itself.
- Backdrops: all samples report `WebGPU Frosted Fallback` in the status bar for Acrylic, so the checks above run on the fallback path, not on the OS acrylic. This is the sample's own text. This pass does not exercise the OS material.
- One window at a time. The mutex serializes headed runs across agents. Window creation can take the foreground when it opens; the run never moves it afterwards.

## Initial results

Run on the build of 14:54 SAST, before the layout, glyph and text-size fixes of the other owners. Rerun results are in the last section.

### hello_desktop_app (960x640)

| Workflow | Evidence | Result |
| --- | --- | --- |
| First frame: title bar, menu, tasks heading, textbox, Add and Run buttons, list of three, status bar | `20261220-125817-*` run_004: drawn, text lines 13 px or taller | pass |
| Click the textbox, type `buy milk`, Enter | list region 18.67 % changed, status bar 2.44 %, status text `Task added`, `4 tasks` | pass |
| Type `call ana`, click Add | list shows `call ana`, `5 tasks`, input cleared | pass (visual; the first region threshold was too tight, now narrowed to the new row) |
| Click a row | highlight moved, 14.86 % | pass |
| `Run background job` | status `Running job #1...`, later `Background job completed`, list row `Finished background job #1 at 13:06:21 UTC` | pass |
| Idle wake: no readback schedule, no input after the click | `PrintWindow` at 3.8 s shows `Running job #1...`, at 7.0 s shows the finished row and `4 tasks` (4.76 % of the region changed) | pass (3 runs) |
| `Ctrl+S` | modal `Saved tasks` shown (95 % of the dialog region changed), `Local\HelloDesktopApp\tasks.txt` written during the run and holds `buy milk` | pass |
| Enter closes the dialog, `Ctrl+Shift+Delete` clears | dialog region and list region both changed | pass |
| Resize to 720x480 | the next readbacks are 720x480, frame drawn | pass |
| Tab x3, `Shift+Tab` | focus ring moved on each; the first Tab did not change the textbox row, the focus went outside the first region (region widened to the whole top 20 %) | rerun pending |
| Close request on an idle window | process exited after `WM_CLOSE` | pass |

### acrylic_bank, sales_dashboard, system_monitor first frames

Real frames at 1360x860, 1440x900 and 1180x760, all drawn, nothing on stderr. Reading the readbacks showed three defects. They are in other owners' code, so no sample was changed:

| Defect | Evidence | Owner |
| --- | --- | --- |
| Content wider than the window: the fourth KPI card, the transfer card and the right chart are cut at the right edge in the bank and the dashboard, the monitor's third card, chart and sections are cut. `horizon-layout::measure` added padding to an explicit `size`. C# `UIComponent.MeasureTreeUntimed` takes `Size` as the final size. Bank KPI card measured 290 px against 262.75 computed (28 px is 2 x 14 padding), the rail 258 against 231. | `20261220-125824-*/shots/run_002.png`, `-125833-*/run_002.png`, `-125842-*/run_003.png` | layout (fix on disk, rerun pending) |
| Button icons draw as an empty box: bank nav buttons and `Send Transfer`, the monitor's backdrop buttons | same readbacks | control glyphs |
| Card captions draw at about 6 to 7 px (`Total Ledger Balance`, `Recent Transactions`, `Quick Wire Transfer`, `Annual Recurring Revenue`, `Active Pipeline`, `Subsystems`, runtime environment lines) | same readbacks | skin text size |

Also seen and not yet assigned: the monitor's tree rows draw their icon over the group label, `Process Resident Set (Linux)` is shown on Windows, and the status bar reads `Backdrop: Acrylic (WebGPU Frosted Fallback)`.

## Workflows staged for the same-resolution rerun

`bank-transactions` (ledger filters, row selection, double-click receipt dialog, right-click context popup, nav and backdrop buttons, resize), `sales-deals` (filter box, deal inspection dialog, live-feed toggle, the three tabs, resize) and `monitor-faces` (F3 overlay faces, backdrop and theme buttons, clear history, resize). Each reuses the first-frame size, so crops stay comparable with the baselines above. Their click positions come from the pre-fix readbacks and are expected to need a pass after the layout fix moves the controls.

## Initial run gaps

- No `Send Transfer` workflow yet: the button sat off the visible area before the layout fix, and a posted click cannot reach it.
- Menu popups (File, Dashboard, Backdrop, Theme) are not driven yet; their item positions are unknown until opened.
- The original driver could not post shifted symbols reliably.
- The OS acrylic and mica materials are not exercised, only the frosted fallback.
- No C# side-by-side was made here; the comparison owner holds that.

## Locked desktop rerun

The scoped command from the Rust workspace is
```powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\HorizonNativePhase1"
.\scripts\verify-desktop.ps1 -Build -Execute -TargetDir $env:CARGO_TARGET_DIR -OutputRoot "$env:LOCALAPPDATA\HorizonGames\desktop-scoped" -MutexWaitSeconds 600
```
The builder invokes `cargo build --locked` with only these four examples. `-FirstFrames` selects the four C# comparisons. The bank and sales first frames request `--backdrop none` like the reference. Other scenarios still exercise the backdrop controls. Each report records the UTC build stamp and SHA-256 per executable. Each workflow has its own window and state directory. The bank's transfers use the sample's local in-memory accounts and queue.

Earlier readbacks passed aggregate size checks even with missing titles and empty KPI badges. The revised catalog separately checks title and badge ink, right-edge content, and the title after live resize. The menu checks look below the bar during opening and dismissal, then require restoration of the same pixels. Row changes are measured after button release and before the next action. The task check parses the saved UTF-8 byte lengths and compares entire rows, which catches duplicated and dropped letters missed by a substring search. Posted mouse, ordinary key, resize and close messages use the sample's own HWND. Text and shortcut chords are injected through InputState. None of these checks exercises OS text composition.

The monitor shows process resident MiB where available, frame time in milliseconds and logical CPU count. The Rust process has no managed GC. The chart switches to frame time when resident memory is unavailable and clears history on a unit change. KPI badges, units, coloured meters and the bank treasury progress label now use the sample's authored values. The bank and sales table context menus resolve a visible row back to the source after filtering, sorting and scrolling. A stable transaction reference or account identifies the selected record across replacement.

### Windows evidence before the next integration

The first 600-second desktop mutex wait expired without launching an app. Retrying from the same locked build produced `desktop-20261220-145455-6275f744437b401fb2e0fe16ac6b013e.json` under the scoped output directory. **0 of 19 scenarios passed overall.** Windows PowerShell returned no exit status for all 19 processes. The new runner retains the process handle and reads the Windows exit code directly after WM_CLOSE. This correction still needs a rerun.

All four C# frame dimensions matched. The centered title probes measured 486, 663, 696 and 387 edge transitions for notes, bank, sales and monitor respectively. The three badge probes measured 220, 169 and 207. Text-run medians in pixels (C# / Rust) were 13 / 14, 10 / 14, 10 / 14 and 13 / 12. These are band measurements, not nominal font sizes. Monitor labels changed to frame time and resident memory. The subsystem tree still started too low and had overlapping icons. At 1100 by 700, transfer fields crossed the card edges and the date column cut off text.

The saved tasks contained both exact entries and delete/undo restored the correct row. Three notes checks lacked a settled frame before the next action. The monitor overlay, theme, backdrop, history and resize checks succeeded independently of the process exit check. Bank filtering, settlement, sorting, receipt and popup checks failed, as did sales filtering, inspection, tabs and live-feed checks. Only monitor passed the menu open and dismissal assertions. The new opt-in scene trace records pointer position, hit name and bounds, capture, focus and emitted actions in each isolated run's stderr. Text entries record lengths only. Compare with the step times and requested client positions in the report before assigning a cause to the missed interactions.

`cargo test --locked -p horizon-ui --test title_menu_geometry --test window_contracts` passed 5 + 9 checks. The four desktop examples compiled with `cargo build --locked` and `cargo check --locked -p horizon --target wasm32-unknown-unknown` using one `--example` argument per app. This evidence predates the pending sizing, press-point, scene diagnostics and workflow test changes.

The first report had 10 workflows with only the missing process status and nine with another 36 failed assertions. Do not count missing statuses as zero. The revised runner distinguishes early exit, missing window, rejected WM_CLOSE, timeout, forced cleanup, unavailable status and nonzero exit. Success requires normal termination after the scoped WM_CLOSE with an observed status of zero. The runner defaults to debug. Add `-Release` to both build and execution when using optimized binaries. It selects `cargo build --locked --release` and the matching directory for checks, hashes, and execution. These remain correctness runs.

## 2026-12-20 desktop follow-up

The scoped native test command was `cargo test --locked -p horizon --no-fail-fast --example hello_desktop_app --example acrylic_bank --example sales_dashboard --example system_monitor`. It passed 15 Notes, two Bank, two Sales and one Monitor test. The same example list passed `cargo check --locked -p horizon --target wasm32-unknown-unknown`. That only checks compilation. The native File regression opens at client (55, 15) at both 960 by 640 and 720 by 480. Escape must leave the list unchanged, then reopening and choosing Clear must remove the tasks. Test scenes use their own in-memory task store. Live cases retain real isolated persistence, with a unique profile, roaming, local, temporary and working directory per process.

Reports and readbacks are under the verification output root on C, HorizonGames/desktop-scoped. The original Release report starting desktop-20261220-160503 passed 18 of 19 with 19 normal exits. Its File click missed because the title content was centered. Keep the original click and use the real title stack with skin spacing. After the shared title, cell padding and modal changes the Release report starting 162100 passed 16 of 19, with 17 normal exits. File opened and dismissed, the task count stayed at three and no command leaked. Monitor at 900 by 600 displayed both diagnostics panels and separate tree branches. At 1100 by 700 Bank showed dates and transfer fields, with long names still clipped to their own cells as in Table.cs. Sales showed the filtered Kestrel result with live notifications temporarily covering the lower right.

### Failure attribution and same-binary controls

Report suffixes below follow desktop-20261220-. The full reports retain binary SHA-256, per-scenario folders, assertions and close results. Event IDs refer only to Windows Application Error 1000 for the matching owned executable. No outside process was modified.

| Case and report | Observed result |
| --- | --- |
| 162100 Monitor first frame, PID 30456 | Window title observed, no readback, nonzero status collected after the close request. The error event preceded that request. |
| 162100 Notes keyboard focus, PID 42168 | Process exited before close, no readback or input. 163002 on the same binary passed and exited zero. |
| 162100 Bank transactions | All eight clicks reached the app and it exited zero. The Debits comparison had no settled frame before Pending. 163029 passed with 3.50% changed against a 1% minimum and exited zero. |
| 162946 Monitor first frame, PID 39440 | Same binary, backtraces enabled, exit before close, empty stdout and stderr and no frame. |
| 163304 explicit DX12 | NVIDIA GeForce RTX 3060 announced Dx12, rendered and exited zero after WM_CLOSE. |
| 163312 explicit Vulkan, PID 27244 | Window appeared, empty stderr before adapter announcement, no readback, exited before close. No selected adapter established. |
| 163319 default | NVIDIA GeForce RTX 3060 announced Vulkan, rendered and exited zero after WM_CLOSE. |

The four startup failures recorded 3221226505 (0xc0000409) and owclient.dll at offset 0x13518c. The low-contention controls used the same Monitor executable (hash prefix 9FBA65C3F94D), a fresh isolated profile for each case and more than 11 GiB available virtual memory at launch. The module alone does not identify a cause. The failed explicit Vulkan control preceded the device diagnostic. The default control selected Vulkan successfully. There is no evidence of a deterministic Vulkan issue or a general fix. The successful monitor-faces and monitor-menu workflows on this binary also preclude treating every launch as a failure.

The original Bank trace shows Debits at 16:23:56.1607955 UTC and Pending at 16:24:00.1499392 UTC. Shot 018 was written at 16:23:59.141 and the next shot at 16:24:00.162, already after Pending. The driver had previously advanced on a fixed schedule, then rejected the late shot during analysis. For plans containing only posted actions, the driver now requires a readback at least 900 ms after release before the next action when a changed or unchanged comparison uses that release. A bounded five-second wait fails the step if the frame is absent. The comparison still rejects a frame belonging to a later action. Text and chord plans use the engine clock and cannot be postponed by the window driver. The original regions, thresholds and File coordinates remain unchanged.

Use `scripts/verify-desktop.ps1 -Build -Execute -Release -Backend dx12` for the explicit path. Backend selection applies only to child launches through WGPU_BACKEND. HORIZON_GPU_TEST enables the adapter announcement. Specifying a backend requires an actual announcement and rejects mismatches. Use `-Backend default` for automatic selection with diagnostics. Omission inherits normal settings.

### Explicit DX12 and endpoint diagnostics

The Release build and original DX12 run used the first invocation below. The two focused controls used the second invocation with each scenario name. The last invocation checks the same executables after driver changes. The output root is on C. The stale override deliberately reuses the already built binaries for the comparisons. Use a fresh build for a different source revision.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'HorizonNativePhase1'
$env:CARGO_BUILD_JOBS = '2'
$env:CARGO_INCREMENTAL = '0'
$out = Join-Path $env:LOCALAPPDATA 'HorizonGames/desktop-scoped'
$common = @('-NoProfile','-ExecutionPolicy','Bypass','-File','scripts/verify-desktop.ps1','-Execute','-Release','-Backend','dx12','-TargetDir',$env:CARGO_TARGET_DIR,'-OutputRoot',$out)
powershell.exe @common -Build -MutexWaitSeconds 600
foreach ($name in 'bank-backdrop','sales-deals') { powershell.exe @common -AllowStale -MutexWaitSeconds 1 -Scenario $name }
powershell.exe @common -AllowStale -MutexWaitSeconds 600
```

The 163824 report had 19 RTX 3060 Dx12 announcements and 19 observed WM_CLOSE exits of zero. **17 of 19** passed (driver exit 1). Bank Debits was released at 16:39:54.8506758 UTC and run_018 was written at 16:39:56.0774755, before Pending at 16:39:56.5926108. It showed five debit rows and 3.50% changed against the original 1% threshold.

- In 164036-6115c2d0/sales-deals the Pipeline press at (259,61) followed shot 047. An intervening move to (882,462) changed the last cursor position before release at that location after shot 050. Shot 053 still showed Overview and the observed change was 2.09% against 5%. A later Overview comparison had no settled frame before resize. The driver sent the same coordinates in both button messages, but winit button events use the latest cursor position in src/keys.rs. The script supplied text only. There is no basis for suppressing real cursor movement in production. The scoped driver now posts a matching move directly before each button endpoint, validates the sequence of scene coordinates, and waits for settled comparisons once the final timed input has played. The 164726 control delivered all six click pairs and the seven-byte query. Pipeline, Regional and Overview changed 45.56%, 75.16% and 50.52%, each above 5%.
- In 164301-88176ef4/bank-backdrop, shots 002 and 010 differed above the RGB sum threshold of 24 at 22 pixels (0.151% against 0.100%). All lay within x=245 through 258, y=78 through 84, between cards. The moving bloom in examples/acrylic_bank/theme.rs also changed this gap before the menu opened. The 164713 control used the bank's public solid option and restored the full original region with 0.000% changed. The acrylic workflow separately opens the Backdrop menu and presses Escape before selecting Mica. Both popup transitions use the original normalized rectangle (0.099,0.052,0.125,0.098) and 4% minimum. Restoration requires at most 0.100% change independently on the navigation card (0.099,0.052,0.081,0.098) and balance card (0.191,0.052,0.033,0.098). Only the solid run asserts pixel restoration across the animated gap. Acrylic here is the sample's requested mode. The on-screen fallback label does not prove OS compositor support.

### Paired comparison handoff

The final report is `%LOCALAPPDATA%\HorizonGames\desktop-scoped\desktop-20261220-164838-9d22c9fc414144348f15ee6c3addf8cb.json`. All 19 workflows passed (232 checks, driver exit 0). All 19 announced NVIDIA GeForce RTX 3060 Dx12 and exited with status zero after WM_CLOSE. SHA-256 matched the original 163824 executables in every case. Sales Pipeline, Regional and Overview changed 45.53%, 75.16% and 50.13%. The stationary Bank region restored with zero change. In acrylic mode both transitions changed 41.66% and both cards restored with zero change. The dynamic gap is excluded only from the acrylic restoration comparisons. No default or Vulkan result is inferred from these DX12 observations.

Run from horizon/rust using the last invocation above. Each process has a fresh C working directory. APPDATA uses state/Roaming, LOCALAPPDATA uses state/Local, and HOME, USERPROFILE, TEMP and TMP use state/Profile. The explicit run sets WGPU_BACKEND=dx12, HORIZON_GPU_TEST=1 and HORIZON_DESKTOP_TRACE=1. HORIZON_QUIT_AFTER, HORIZON_VSYNC, HORIZON_LOG_LOOPS, HORIZON_SCREENSHOT and HORIZON_INPUT_SCRIPT are cleared before applying the case-specific input script, loop arguments and readback spec (shots/run.png@1+Nx0.5 where N depends on the plan, omitted for no-shot cases). The driver holds Local\HorizonPhase1LiveDesktop across owned launches. It sends messages only to owned windows.

Binaries are under %LOCALAPPDATA%\HorizonNativePhase1\release\examples. Reference PNGs and SHA256.txt are under %LOCALAPPDATA%\HorizonReferencePhase1\reference-captures. C# paths below are relative to the Rust directory. These are existing capture assets. This run did not rebuild the reference.

| Rust executable | C# project | Reference |
| --- | --- | --- |
| hello_desktop_app.exe | ../samples/HelloDesktopApp/HelloDesktopApp.csproj | csharp-hello-desktop-app-960x640.png |
| acrylic_bank.exe | ../samples/AcrylicBank/AcrylicBank.csproj | csharp-acrylic-bank-1360x860.png |
| sales_dashboard.exe | ../samples/SalesDashboard/SalesDashboard.csproj | csharp-sales-dashboard-1440x900.png |
| system_monitor.exe | ../samples/SystemMonitor/SystemMonitor.csproj | csharp-system-monitor-1180x760.png |
