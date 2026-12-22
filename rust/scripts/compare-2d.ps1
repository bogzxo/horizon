<#
.SYNOPSIS
  Opt-in, offline phase-end matrix: paired C# and Rust 2D runs, checks, captures, allocation passes and the
  relevant C# tests, on this host (Windows PowerShell 5.1 and 7+). Files: this script, compare-2d\lib.ps1
  (helpers) and compare-2d\matrix.psd1 (what is paired, and what is known not to be).

.DESCRIPTION
  Safe by default. With no -Execute the script reads its inputs, validates them and PRINTS the plan: every command,
  environment value, output path and bound. Nothing is built, launched or written until -Execute is given. It was
  written without being run; the only checks made are parser and static review.

  STAGES (-Stage, several allowed, default Timing)
    Timing      Paired timed runs of gallery ids (-Workload) and native samples (-Sample), -Repetitions each,
                interleaved C#/Rust. Frame metrics come from the engines' own HORIZON_LOG_LOOPS lines.
    Capture     One picture, or a numbered series (-ShotCount/-ShotEvery), per pair and side with
                HORIZON_SCREENSHOT. Separate runs from Timing because readback costs frame time.
    Checks      The engines' own self-check suites: C# "Horizon.Testing --checks" against Rust
                "gallery2d --checks --report --report-json". Failures and skips are parsed per check scene.
    Allocation  Separate opt-in pass, never mixed into Timing. C#: the gallery pairs with HORIZON_LOG_ALLOCATIONS.
                Rust: a second build with --features allocation-counts (own target dir; the feature installs a
                global allocator) running the two allocation checks. Without the feature those checks report a
                skip, which is recorded as unavailable and is never a pass.
    Discover    "dotnet test --list-tests" with the same filter as Tests. Lists what the filter selects, runs none, and
                fails on an empty selection, a class of matrix.psd1 that selects nothing, a selected class that is
                not in the list, or a test name that looks 3D. It still builds Horizon.Tests, which compiles the 3D
                projects it references. Tests always runs it first and does not run when it fails.
    Tests       The C# Horizon.Tests 2D/UI classes of matrix.psd1 through "dotnet test" with a .trx report. Rust
                tests are not run here: use scripts\verify.ps1 -Test.
    Resize      Live resize and idle wake. Needs -DriveWindows. A small window driver (compare-2d\windows.ps1) finds
                the one visible top-level window of the process this run started (or its descendants), leaves it
                idle, asks for fixed client sizes (-ResizeSizes) with SetWindowPos, waits until the window system
                reports exactly that client size, leaves it alone again, then posts WM_CLOSE to that window. No
                title matching, no mouse or keyboard input, no foreground change, no other window, no elevation.
                Frame evidence is the engine loop log (Render intervals wholly inside each phase) and, with
                -ResizeCaptures, a separate run with a picture series whose sizes are matched to the confirmed
                client sizes. The confirm time is window-system feedback, never frame latency. Pairs in game mode
                render continuously, so their idle phases are not idle; the event-driven samples are the default.

  WHAT IS PAIRED. Gallery ids are the intersection of Horizon.Testing/Host/TestCatalog.cs and
  examples/gallery2d/catalog.rs outside the Checks level, read from those files at run time, minus 3D and the
  ids matrix.psd1 lists as incomparable (they run, but never enter a ratio). Samples are the rows of
  matrix.psd1 (HelloGame, HelloDesktopApp, AcrylicBank, SalesDashboard, SystemMonitor). A shared name proves
  nothing about equal work; read the captures.

  EQUIVALENT CONDITIONS. Release on both; vsync off (HORIZON_VSYNC=off, both read it); audio off (HORIZON_AUDIO=off);
  the same requested duration, loop-log interval and screenshot time; the same HORIZON_INPUT_SCRIPT file when
  -InputScript is given. Each run starts in its own empty folder and Rust gets no files from the repository.
  Window size is each program's own: C# Horizon.Testing is fixed at 1600x900, so a gallery -Resolution other than
  1600x900 needs -Side Rust. -SpriteCount, -Seed and -UiCache exist only in Rust and are refused with C#.

  BOUNDED EXIT (-Bound). Script (default): HORIZON_INPUT_SCRIPT with a last line "<s> quit", read by both engines
  (the Rust gallery also gets --quit-after <s+5> as a backstop). QuitFlag: the program's own --quit-after, only
  where both sides have one (matrix.psd1), and it switches those samples to game mode. Kill: no cooperative exit;
  the runner stops its own pid at <s> and records boundedBy=hard-kill. Every run also has a hard timeout
  (-TimeoutPaddingSec past <s>) that stops only the pid and children this script started, by pid, never by name.
  A timeout is a failure, not a result.

  ISOLATION. Everything is written under <rust>\target\compare-2d (refused elsewhere):
      cargo\  cargo-alloc\    CARGO_TARGET_DIR of the normal and the allocation-counts Rust builds
      csharp\ csharp-tests\   dotnet --artifacts-path: no bin\ or obj\ in any C# source folder
      dotnet-home\ nuget-cache\ nuget-plugins\   DOTNET_CLI_HOME and NuGet caches for the child dotnet only
      nuget.offline.config    one source, the existing global packages folder (or -NuGetSource)
      runs\<id>\<run>\        stdout.log stderr.log input.txt shot*.png report.json ... per run
      runs\<id>\results.json results.csv summary.md
  Environment variables are set only in the child's process block and put back; no profile, registry, PATH or
  config file is changed. cargo runs --offline --locked; dotnet restores only from the offline config; nothing is
  downloaded or installed. Cargo still uses the user's CARGO_HOME for its registry cache (read, plus its lock
  file). Horizon.Testing writes its skin and render-scale memory files beside its exe, inside csharp\.

  WHAT IS MEASURED, AND WHAT IS NOT
    wall     wallSec = process start to exit, startup and teardown included. Not a frame time.
    frame    From "<loop> at <n> a second, <x> ms a turn (<y> at worst)": turns per second, mean CPU work per turn
             and worst turn per interval; the first -WarmupIntervals are dropped, then median (rate, ms) and max
             (worst). Not present latency, not GPU time. The engines name their loops differently; only the loop
             called Render is paired, and in an event-driven sample (mode application) its rate is idle redraw
             demand, not throughput.
    gpu/vram C# prints "GPU <x> ms a frame" and "device <x> MB in use"; Rust prints neither (field stays empty).
             -GpuMemory adds the OS counter '\GPU Process Memory(*)\Dedicated Usage' per pid where it exists.
    memory   OS working set and private bytes, sampled every -SampleSec (peak of samples).
    alloc    Only from the Allocation stage. C# bytes per turn, never compared with Rust, whose counters give
             check pass/skip only.
    capture  Existence, size, width, height and SHA256 of each file. No pixel diff: the two sides draw different
             chrome, so a hash difference proves nothing.
  A value that was not printed or could not be read is empty and listed under "unavailable". A pair is only given
  a ratio when both sides have at least -MinValidRuns valid runs (exit 0 or expected kill, no timeout, at least
  two measured Render intervals) and matrix.psd1 does not call the pair incomparable. Ratios state a number and
  whether the min..max ranges overlap; they never say faster, slower or pass.

  PAIRED A/B FOR A CHANGE. -RustBaselineExe <older gallery2d.exe> adds a third side, RustBaseline, interleaved
  with the others so drift hits all alike; the summary compares Rust against it with -RegressionPct (default 10)
  and the range-overlap guard. -Baseline <earlier results.json> compares Rust medians with a stored run when host,
  duration, loop interval and build mode match; otherwise it says why it did not compare.

  GPU DIAGNOSTICS (-GpuDiagnostics, Rust timing runs only). Sets HORIZON_GPU_DIAGNOSTICS=1 and reads the stderr line
  "[Gpu] queue_ms=<ms|unavailable> allocator_bytes=<n|unavailable>" the engine prints about once a second. queue_ms is
  the latest completed GPU queue interval around the 2D pipeline (no capture, no present). allocator_bytes is wgpu
  total_allocated_bytes: allocator state, not VRAM capacity and not a per-frame allocation. They are reported in their
  own section, with "unavailable" samples counted and never zeroed, apart from the C# "GPU x ms a frame" line, which
  has a different scope. No ratio between them is ever formed.

  IMAGE COMPARISON. After the Capture stage, paired C# and Rust pictures of the same size are compared (alpha ignored):
  differing pixel share, mean absolute difference per channel, RMSE, PSNR, maximum, a histogram by largest channel
  difference, the bounding box of differing pixels, a tile grid (-DiffTiles, default 4x3) with the five most different
  tiles, optional -DiffIgnore rectangles that are masked out, an amplified difference picture and a side-by-side
  picture (C#, Rust, difference). Pictures of different sizes are not scaled or cropped: they are reported as not
  compared. No threshold is applied and none of the numbers is a parity verdict. -NoImageDiff skips it.

  CHECKS (2D ONLY). Nothing here can run a 3D scene. Horizon.Testing --checks has no id filter (it queues every check
  scene, two of them 3D) and a check started by id is never judged or reported, so the C# half uses a harness: the
  overlay project compare-2d\checks2d, which compiles the ORIGINAL Horizon.Testing sources in place (linked, not
  copied, not edited) with its own entry point. That entry point gives the original TestHost only the check scenes
  of matrix.psd1 CSharpChecks2D (passed as --allow), after refusing any id that is unknown, not a check, on its
  3D denylist or whose Shows list names 3D, and writes the original CheckReport to report.json. Same scenes, same
  assertions, same "[Checks] ..." lines and exit code (the failed total), same fixed 1600x900 window. Differences are
  listed in docs\coverage\comparisons.md. Checks the runner makes on both sides: a readable report; no scene
  missing, unexpected or twice; counts add up; for C# the stdout lines, the final summary line, the exit code and the
  report file agree. Any of those failing is a failure, a skip is "unavailable". No report is ever synthesised.
  The checks run without an input script: it adds a scripted gamepad that a navigation check might see. A hung check
  ends at -CheckRunTimeoutSec by the runner stopping its own pid (the original desktop has no check timeout either).

  EDITOR BRIDGE. HORIZON_EDITOR_BRIDGE is cleared in the environment of every child this script launches (and only
  there), so no run auto-connects to an editor. Its inherited value, if any, is recorded in results.json.

  EXIT CODES  0 nothing failed and nothing was unavailable; 1 a build, run, timeout, check or test failed (see
  "failures" in results.json); 2 usage or setup error; 3 nothing failed but something was unavailable or skipped.

.PARAMETER Workload      Gallery ids, or * for every shared one. Default sprites when no -Sample is given.
.PARAMETER Sample        Sample ids from matrix.psd1 (hello-game, hello-desktop-app, acrylic-bank, sales-dashboard, system-monitor) or *.
.PARAMETER Stage         Timing, Capture, Checks, Allocation, Discover, Tests, Resize (default Timing).
.PARAMETER Side          Both (default), Rust or CSharp.
.PARAMETER Execute       Actually run. Without it only the plan is printed.
.PARAMETER Build         With -Execute: build what the stages need into the isolated output first.
.PARAMETER RustExe       Prebuilt gallery2d.exe for the Rust side (build mode NOT verified).
.PARAMETER RustTargetDir  CARGO_TARGET_DIR of the normal release build (default <OutputRoot>\cargo): the runner looks for release\examples\<id>.exe there and a -Build uses it. Use it to reuse a build made elsewhere, e.g. on C:.
.PARAMETER RustSampleDir  Folder containing prebuilt Rust sample executables (<example>.exe). Overrides RustTargetDir for samples without rebuilding or modifying originals.
.PARAMETER RustAllocTargetDir  The same for the allocation-counts build (default <OutputRoot>\cargo-alloc). It must differ from RustTargetDir: the feature changes every crate and the second build would replace the first's exes.
.PARAMETER CSharpExe     Prebuilt Horizon.Testing.exe for the C# side (build mode NOT verified).
.PARAMETER CSharpSampleBinRoot  Folder containing preserved C# sample release directories (<Sample>\release\<Sample>.exe). Overrides OutputRoot\csharp\bin for samples without rebuilding or modifying originals.
.PARAMETER RustBackend   Backend request for Rust child processes: inherit (default), default, dx12, or vulkan. When not inherit, sets HORIZON_GPU_TEST=1 and records the announced adapter/backend.
.PARAMETER DesktopTrace  Set HORIZON_DESKTOP_TRACE=1 for child processes.
.PARAMETER RustBaselineExe  An older gallery2d.exe to pair against Rust (gallery pairs only).
.PARAMETER Baseline      A results.json from an earlier run to compare Rust medians with.
.PARAMETER Repetitions   Timing runs per pair and side (1-20, default 3).
.PARAMETER DurationSec   Requested run length (default 20, min 6).
.PARAMETER LogLoopsSec   Loop statistics interval (default 2); DurationSec >= (WarmupIntervals+2)*LogLoopsSec.
.PARAMETER WarmupIntervals  Leading loop-log intervals dropped (default 1).
.PARAMETER Resolution    Gallery window size on the Rust side (default 1600x900; C# is fixed).
.PARAMETER CaptureAtSec  Seconds into the run of the first picture (default 5).
.PARAMETER ShotCount     Pictures per capture run (default 1). ShotEvery is the gap in seconds (default 1).
.PARAMETER Bound         Script (default), QuitFlag or Kill, see BOUNDED EXIT.
.PARAMETER InputScript   A HORIZON_INPUT_SCRIPT file played on every side; copied per run with a quit line appended.
.PARAMETER GpuMemory     Sample the OS per-process dedicated VRAM counter (slow, about a second a sample).
.PARAMETER AudioOn       Leave audio on (default HORIZON_AUDIO=off).
.PARAMETER NuGetSource   Folder or feed for the C# restore instead of the global packages folder.
.PARAMETER AllowLockUpdate  Drop --locked from cargo (may rewrite Cargo.lock: user state).
.PARAMETER RegressionPct Threshold for the A/B and -Baseline verdicts (default 10).
.PARAMETER MinValidRuns  Valid runs each side needs for a ratio (default 2).
.PARAMETER CheckTimeoutSec  Rust --check-timeout per check scene (default 120; C# has none).
.PARAMETER CheckRunTimeoutSec  Hard timeout of a whole checks run (default 3600).
.PARAMETER TestTimeoutSec   Hard timeout of the dotnet test run (default 1800).
.PARAMETER BuildOnly       With -Execute -Build: build what the stages need (for Checks, the overlay with the original sources, shaders and
                            Assets), write build-only.json, and stop. Nothing is launched and no test or check runs.
.PARAMETER LiveDesktopWaitSec  Longest wait (default 900) for the shared desktop mutex Local\HorizonPhase1LiveDesktop before a headed run
                            (specs, resize, checks). It is taken after the builds and released when those runs end. If another process holds
                            it for longer, the headed runs are not started and a 'live-desktop' failure says so. An abandoned mutex counts as
                            acquired. Discovery and the dotnet tests are not headed and never take it.
.PARAMETER MaxCpu            MSBuild -maxcpucount for every dotnet build, discovery and test the runner starts (default 4, so a build
                            shares the machine with other work).
.PARAMETER TestFilter    Replace the filter built from matrix.psd1.
.PARAMETER OutputRoot    Where every run writes (builds, caches, logs, reports). Default $env:HORIZON_COMPARE_OUTPUT_ROOT when set,
                            else <rust>\target\compare-2d. Must be inside <rust>\target unless -AllowExternalOutputRoot is given.
.PARAMETER AllowExternalOutputRoot  Lets -OutputRoot (or the variable) be a folder outside <rust>\target, for constrained storage,
                            e.g. a task folder under %LOCALAPPDATA% on another drive. Refused when it is a drive root, a folder of
                            the C# or Rust sources, or a parent of either; nothing outside the folder is written.
.PARAMETER TestArtifactsPath  An existing --artifacts-path of an earlier Horizon.Tests build (it must hold
                            bin\Horizon.Tests\release\Horizon.Tests.dll). Discovery and tests then run with --no-build --no-restore
                            against it and build nothing. The run reports how many sources are newer than that binary.
.PARAMETER DriveWindows   Required for the Resize stage: accept that the runner resizes and closes the run's own window.
.PARAMETER ResizeSizes   Client sizes to ask for, in order, each WxH from 320x240 to 3840x2160 (default 1280x720,960x600,1600x900).
.PARAMETER ResizeIdleSec Idle stretch before the first change (default 10; at least (warm-up + 2) loop intervals).
.PARAMETER ResizeSettleSec  Idle stretch after each confirmed size (default 6; at least 2 loop intervals).
.PARAMETER ResizeConfirmSec Longest wait for the window to report the requested size (default 5, 1 to 30).
.PARAMETER ResizeFinalIdleSec  Last idle stretch before the close request (default 8).
.PARAMETER ResizeWindowWaitSec Longest wait for the program's window to appear (default 40).
.PARAMETER ResizeCloseGraceSec Time the program gets to leave after WM_CLOSE before the runner stops its own pid (default 10).
.PARAMETER ResizeCaptures  Also run each resize pair with a picture series (a separate run, because readback perturbs idle).
.PARAMETER GpuDiagnostics  Rust timing runs: HORIZON_GPU_DIAGNOSTICS=1, see GPU DIAGNOSTICS.
.PARAMETER DiffTiles     Tile grid of the image comparison, COLSxROWS (default 4x3).
.PARAMETER DiffIgnore    Rectangles x,y,w,h masked out of the image comparison (for example a host strip).
.PARAMETER DiffAmplify   Multiplier for the difference picture (default 4). It changes the picture only, not the numbers.
.PARAMETER NoImageDiff   Skip the image comparison after the Capture stage.
.PARAMETER Capture       Deprecated: same as adding the Capture stage. SkipTiming: drop the Timing stage.

.EXAMPLE
  .\scripts\compare-2d.ps1                                          # plan only, sprites
  .\scripts\compare-2d.ps1 -Workload sprites,ui-layouts,ui-controls,pacing -Stage Timing,Capture -Execute -Build
  .\scripts\compare-2d.ps1 -Sample * -Stage Timing,Capture -Execute -Build
  .\scripts\compare-2d.ps1 -Stage Checks,Tests -Execute -Build
  .\scripts\compare-2d.ps1 -Workload pacing -Stage Allocation -Execute -Build
  .\scripts\compare-2d.ps1 -Workload sprites -RustBaselineExe D:\old\gallery2d.exe -Execute -Build
  .\scripts\compare-2d.ps1 -Stage Discover -Execute                    # what the C# test filter selects, nothing run
  .\scripts\compare-2d.ps1 -Stage Resize -DriveWindows -Execute -Build   # event-driven samples, 3 sizes, idle and wake
  .\scripts\compare-2d.ps1 -Sample system-monitor -Stage Resize -DriveWindows -ResizeCaptures -Execute -Build
  .\scripts\compare-2d.ps1 -Workload sprites -GpuDiagnostics -Execute -Build   # adds Rust [Gpu] queue_ms and allocator_bytes
  .\scripts\compare-2d.ps1 -Workload ui -Stage Capture -DiffIgnore 0,0,1600,32 -Execute -Build
#>
[CmdletBinding()]
param(
    [string[]]$Workload = @(),
    [string[]]$Sample = @(),
    [ValidateSet('Timing', 'Capture', 'Checks', 'Allocation', 'Tests', 'Discover', 'Resize')]
    [string[]]$Stage = @('Timing'),
    [ValidateSet('Both', 'Rust', 'CSharp')]
    [string]$Side = 'Both',
    [switch]$Execute,
    [switch]$Build,
    [switch]$BuildOnly,
    [switch]$AllowExternalOutputRoot,
    [string]$TestArtifactsPath = '',
    [string]$RustRoot = '',
    [string]$CSharpRoot = '',
    [string]$OutputRoot = '',
    [string]$RustExe = '',
    [string]$RustTargetDir = '',
    [string]$RustSampleDir = '',
    [string]$RustAllocTargetDir = '',
    [string]$CSharpExe = '',
    [string]$CSharpSampleBinRoot = '',
    [ValidateSet('inherit', 'default', 'dx12', 'vulkan')]
    [string]$RustBackend = 'inherit',
    [switch]$DesktopTrace,
    [string]$RustBaselineExe = '',
    [string]$Baseline = '',
    [ValidateRange(1, 20)]
    [int]$Repetitions = 3,
    [double]$DurationSec = 20,
    [double]$LogLoopsSec = 2,
    [ValidateRange(0, 10)]
    [int]$WarmupIntervals = 1,
    [string]$Resolution = '1600x900',
    [double]$CaptureAtSec = 5,
    [ValidateRange(1, 50)]
    [int]$ShotCount = 1,
    [double]$ShotEvery = 1,
    [ValidateSet('Script', 'QuitFlag', 'Kill')]
    [string]$Bound = 'Script',
    [string]$InputScript = '',
    [switch]$GpuMemory,
    [double]$SampleSec = 1,
    [switch]$AudioOn,
    [string]$NuGetSource = '',
    [switch]$AllowLockUpdate,
    [double]$RegressionPct = 10,
    [ValidateRange(1, 20)]
    [int]$MinValidRuns = 2,
    [int]$CheckTimeoutSec = 120,
    [int]$CheckRunTimeoutSec = 3600,
    [int]$TestTimeoutSec = 1800,
    [int]$MaxCpu = 4,
    [ValidateRange(1, 86400)]
    [int]$LiveDesktopWaitSec = 900,
    [string]$TestFilter = '',
    [int]$TimeoutPaddingSec = 60,
    [int]$BuildTimeoutSec = 3600,
    [int]$SpriteCount = 0,
    [string]$Seed = '',
    [ValidateSet('', 'on', 'off')]
    [string]$UiCache = '',
    [switch]$Capture,
    [switch]$SkipTiming,
    [switch]$DriveWindows,
    [string[]]$ResizeSizes = @('1280x720', '960x600', '1600x900'),
    [double]$ResizeIdleSec = 10,
    [double]$ResizeSettleSec = 6,
    [double]$ResizeConfirmSec = 5,
    [double]$ResizeFinalIdleSec = 8,
    [double]$ResizeWindowWaitSec = 40,
    [double]$ResizeCloseGraceSec = 10,
    [switch]$ResizeCaptures,
    [switch]$GpuDiagnostics,
    [string]$DiffTiles = '4x3',
    [string[]]$DiffIgnore = @(),
    [ValidateRange(1, 32)]
    [int]$DiffAmplify = 4,
    [switch]$NoImageDiff
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $scriptDir 'compare-2d\lib.ps1')
. (Join-Path $scriptDir 'compare-2d\windows.ps1')
. (Join-Path $scriptDir 'compare-2d\images.ps1')
$inv = $script:Inv
$utf8 = $script:Utf8

function Fail([string]$Message) { Write-Host "compare-2d: $Message"; exit 2 }

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { Fail 'Windows only (taskkill, CIM, .exe paths).' }

# ---- paths ---------------------------------------------------------------------------------------------------
if (-not $RustRoot) { $RustRoot = Split-Path -Parent $scriptDir }
$RustRoot = [System.IO.Path]::GetFullPath($RustRoot)
if (-not $CSharpRoot) { $CSharpRoot = Split-Path -Parent $RustRoot }
$CSharpRoot = [System.IO.Path]::GetFullPath($CSharpRoot)
$testingProj = Join-Path $CSharpRoot 'Horizon.Testing\Horizon.Testing.csproj'
$testsProj = Join-Path $CSharpRoot 'Horizon.Tests\Horizon.Tests.csproj'
$checksProj = Join-Path $scriptDir 'compare-2d\checks2d\Horizon.Testing.Checks2D.csproj'
foreach ($need in @((Join-Path $RustRoot 'Cargo.toml'), (Join-Path $RustRoot 'examples\gallery2d.rs'), (Join-Path $RustRoot 'examples\gallery2d\catalog.rs'),
        $testingProj, (Join-Path $CSharpRoot 'Horizon.Testing\Host\TestCatalog.cs'), (Join-Path $scriptDir 'compare-2d\matrix.psd1'))) {
    if (-not (Test-Path -LiteralPath $need)) { Fail "missing $need" }
}
$targetRoot = [System.IO.Path]::GetFullPath((Join-Path $RustRoot 'target')).TrimEnd('\') + '\'
if (-not $OutputRoot -and $env:HORIZON_COMPARE_OUTPUT_ROOT) { $OutputRoot = $env:HORIZON_COMPARE_OUTPUT_ROOT }
if (-not $OutputRoot) { $OutputRoot = Join-Path $RustRoot 'target\compare-2d' }
$OutputRoot = [System.IO.Path]::GetFullPath($OutputRoot).TrimEnd('\')
$insideTarget = (($OutputRoot + '\').StartsWith($targetRoot, [StringComparison]::OrdinalIgnoreCase) -and (($OutputRoot + '\') -ne $targetRoot))
if (-not $insideTarget) {
    if (-not $AllowExternalOutputRoot) { Fail "-OutputRoot must be a folder inside $targetRoot (got $OutputRoot); give -AllowExternalOutputRoot to use a folder elsewhere" }
    $outWithSlash = $OutputRoot + '\'
    if ([System.IO.Path]::GetPathRoot($outWithSlash) -eq $outWithSlash) { Fail "-OutputRoot must not be a drive root (got $OutputRoot)" }
    foreach ($guard in @($RustRoot, $CSharpRoot)) {
        $g = $guard.TrimEnd('\') + '\'
        if ($outWithSlash.StartsWith($g, [StringComparison]::OrdinalIgnoreCase) -or $g.StartsWith($outWithSlash, [StringComparison]::OrdinalIgnoreCase)) {
            Fail "-OutputRoot $OutputRoot overlaps the source tree $guard; pick a folder that is neither inside it nor a parent of it"
        }
    }
}
$cargoTarget = if ($RustTargetDir) { [System.IO.Path]::GetFullPath($RustTargetDir) } else { Join-Path $OutputRoot 'cargo' }
$cargoAllocTarget = if ($RustAllocTargetDir) { [System.IO.Path]::GetFullPath($RustAllocTargetDir) } else { Join-Path $OutputRoot 'cargo-alloc' }
if ($cargoTarget -eq $cargoAllocTarget) { Fail '-RustTargetDir and -RustAllocTargetDir must be different folders' }
$csArtifacts = Join-Path $OutputRoot 'csharp'
$csTestArtifacts = Join-Path $OutputRoot 'csharp-tests'
$offlineConfig = Join-Path $OutputRoot 'nuget.offline.config'
$runId = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
$runDir = Join-Path $OutputRoot "runs\$runId"

# ---- stages, selection ---------------------------------------------------------------------------------------
$stages = New-Object System.Collections.Generic.List[string]
foreach ($s in $Stage) { if (-not $stages.Contains($s)) { $stages.Add($s) } }
if ($Capture -and -not $stages.Contains('Capture')) { $stages.Add('Capture') }
if ($SkipTiming) {
    if (-not $stages.Contains('Capture')) { Fail '-SkipTiming only makes sense with the Capture stage' }
    $null = $stages.Remove('Timing')
}
$needsPairs = $stages.Contains('Timing') -or $stages.Contains('Capture') -or $stages.Contains('Allocation') -or $stages.Contains('Resize')

$matrix = Import-PowerShellDataFile -Path (Join-Path $scriptDir 'compare-2d\matrix.psd1')
$csIds = @(Get-CatalogIds (Join-Path $CSharpRoot 'Horizon.Testing\Host\TestCatalog.cs') 'csharp')
$rsIds = @(Get-CatalogIds (Join-Path $RustRoot 'examples\gallery2d\catalog.rs') 'rust')
if ($csIds.Count -eq 0 -or $rsIds.Count -eq 0) { Fail "could not read the catalogs ($($csIds.Count) C# ids, $($rsIds.Count) Rust ids)" }
$rsNonCheck = @($rsIds | Where-Object { $_.Level -ne 'Checks' } | ForEach-Object { $_.Id })
$sharedIds = @($csIds | Where-Object { $_.Level -ne 'Checks' } | ForEach-Object { $_.Id } |
    Where-Object { $rsNonCheck -contains $_ -and $matrix.GalleryExclude -notcontains $_ })
$onlyCs = @($csIds | Where-Object { $_.Level -ne 'Checks' } | ForEach-Object { $_.Id } | Where-Object { $sharedIds -notcontains $_ -and $matrix.GalleryExclude -notcontains $_ })
$onlyRs = @($rsIds | Where-Object { $_.Level -ne 'Checks' } | ForEach-Object { $_.Id } | Where-Object { $sharedIds -notcontains $_ -and $matrix.GalleryExclude -notcontains $_ })
$checkIdsCs = @($csIds | Where-Object { $_.Level -eq 'Checks' } | ForEach-Object { $_.Id })
$checkIdsRs = @($rsIds | Where-Object { $_.Level -eq 'Checks' } | ForEach-Object { $_.Id })

if ($needsPairs -and $Workload.Count -eq 0 -and $Sample.Count -eq 0) {
    # Resize alone defaults to the event-driven samples, the only programs where an idle phase means something.
    if ($stages.Contains('Resize') -and -not ($stages.Contains('Timing') -or $stages.Contains('Capture') -or $stages.Contains('Allocation'))) {
        $Sample = @($matrix.Samples | Where-Object { $_.Mode -eq 'application' } | ForEach-Object { $_.Id })
    } else { $Workload = @('sprites') }
}
if ($Workload -contains '*') { $Workload = $sharedIds }
$sampleIds = @($matrix.Samples | ForEach-Object { $_.Id })
if ($Sample -contains '*') { $Sample = $sampleIds }
foreach ($w in $Workload) { if ($sharedIds -notcontains $w) { Fail "-Workload '$w' is not a shared gallery id. Shared: $($sharedIds -join ', ')" } }
foreach ($s in $Sample) { if ($sampleIds -notcontains $s) { Fail "-Sample '$s' is not in matrix.psd1. Known: $($sampleIds -join ', ')" } }
$Workload = @($Workload | Select-Object -Unique)
$Sample = @($Sample | Select-Object -Unique)

# ---- argument validation -------------------------------------------------------------------------------------
$sides = @()
if ($Side -eq 'Both' -or $Side -eq 'Rust') { $sides += 'Rust' }
if ($Side -eq 'Both' -or $Side -eq 'CSharp') { $sides += 'CSharp' }
$galleryPairsPresent = $Workload.Count -gt 0
if ($RustBaselineExe) {
    if ($sides -notcontains 'Rust') { Fail '-RustBaselineExe needs the Rust side' }
    if ($Sample.Count -gt 0) { Fail '-RustBaselineExe pairs the gallery only; drop -Sample' }
    $RustBaselineExe = [System.IO.Path]::GetFullPath($RustBaselineExe)
}
$resMatch = [regex]::Match($Resolution, '^(\d{3,5})x(\d{3,5})$')
if (-not $resMatch.Success) { Fail "-Resolution must look like 1600x900 (got '$Resolution')" }
if ([int]$resMatch.Groups[1].Value -lt 320 -or [int]$resMatch.Groups[2].Value -lt 240) { Fail 'the Rust gallery clamps below 320x240' }
$rustOnlyFlags = ($SpriteCount -gt 0) -or ($Seed -ne '') -or ($UiCache -ne '')
if ($sides -contains 'CSharp') {
    if ($rustOnlyFlags) { Fail '-SpriteCount, -Seed and -UiCache have no C# counterpart; use -Side Rust or drop them.' }
    if ($galleryPairsPresent -and $Resolution -ne '1600x900') { Fail 'Horizon.Testing is fixed at 1600x900; another -Resolution needs -Side Rust.' }
}
if ($Seed -ne '' -and $Seed -notmatch '^(0[xX][0-9a-fA-F]{1,16}|\d{1,20})$') { Fail "-Seed must be decimal or 0x hex (got '$Seed')" }
if ($BuildOnly -and -not ($Build -and $Execute)) { Fail '-BuildOnly needs -Execute and -Build' }
if ($DurationSec -lt 6 -or $DurationSec -gt 3600) { Fail '-DurationSec must be 6 to 3600' }
if ($LogLoopsSec -lt 0.5) { Fail '-LogLoopsSec must be at least 0.5' }
if ($DurationSec -lt (($WarmupIntervals + 2) * $LogLoopsSec)) { Fail "-DurationSec $DurationSec is too short for $WarmupIntervals warm-up and 2 measured intervals of $LogLoopsSec s" }
if ($stages.Contains('Capture') -and $DurationSec -lt ($CaptureAtSec + ($ShotCount - 1) * $ShotEvery + 2)) { Fail '-DurationSec must be at least -CaptureAtSec + (ShotCount-1)*ShotEvery + 2' }
if ($SampleSec -lt 0.25) { Fail '-SampleSec must be at least 0.25' }
if ($InputScript) {
    $InputScript = [System.IO.Path]::GetFullPath($InputScript)
    if (-not (Test-Path -LiteralPath $InputScript -PathType Leaf)) { Fail "-InputScript not found: $InputScript" }
}
if ($Baseline) {
    $Baseline = [System.IO.Path]::GetFullPath($Baseline)
    if (-not (Test-Path -LiteralPath $Baseline -PathType Leaf)) { Fail "-Baseline not found: $Baseline" }
}
$resizeSizes = @()
$resizeShotEvery = 1
$resizeShotCount = 1
if ($stages.Contains('Resize')) {
    if (-not $DriveWindows) { Fail 'the Resize stage resizes and closes the one window of each process this run starts (SetWindowPos and WM_CLOSE, no mouse or keyboard input, no other window). Add -DriveWindows to accept that.' }
    if ($InputScript) { Fail '-InputScript is refused with the Resize stage: scripted input would wake an idle program and spoil the idle phases.' }
    foreach ($z in $ResizeSizes) {
        $zm = [regex]::Match($z, '^(\d{3,4})x(\d{3,4})$')
        if (-not $zm.Success) { Fail "-ResizeSizes entries look like 1280x720 (got '$z')" }
        $zw = [int]$zm.Groups[1].Value; $zh = [int]$zm.Groups[2].Value
        if ($zw -lt 320 -or $zw -gt 3840 -or $zh -lt 240 -or $zh -gt 2160) { Fail "-ResizeSizes '$z' is outside the bounded range 320x240 to 3840x2160" }
        $resizeSizes += , @($zw, $zh)
    }
    if ($resizeSizes.Count -lt 1 -or $resizeSizes.Count -gt 8) { Fail '-ResizeSizes takes 1 to 8 sizes' }
    if ($ResizeIdleSec -lt (($WarmupIntervals + 2) * $LogLoopsSec)) { Fail "-ResizeIdleSec must be at least (warm-up + 2) * -LogLoopsSec = $((($WarmupIntervals + 2) * $LogLoopsSec)) s" }
    if ($ResizeSettleSec -lt (2 * $LogLoopsSec)) { Fail "-ResizeSettleSec must be at least 2 * -LogLoopsSec = $((2 * $LogLoopsSec)) s so a whole interval can fall inside it" }
    if ($ResizeFinalIdleSec -lt (2 * $LogLoopsSec)) { Fail "-ResizeFinalIdleSec must be at least 2 * -LogLoopsSec = $((2 * $LogLoopsSec)) s" }
    if ($ResizeConfirmSec -lt 1 -or $ResizeConfirmSec -gt 30) { Fail '-ResizeConfirmSec must be 1 to 30' }
    if ($ResizeWindowWaitSec -lt 5 -or $ResizeWindowWaitSec -gt 300) { Fail '-ResizeWindowWaitSec must be 5 to 300' }
    if ($ResizeCloseGraceSec -lt 2 -or $ResizeCloseGraceSec -gt 60) { Fail '-ResizeCloseGraceSec must be 2 to 60' }
    $resizeCover = 30 + $ResizeIdleSec + $resizeSizes.Count * ($ResizeConfirmSec + $ResizeSettleSec) + $ResizeFinalIdleSec
    $resizeShotEvery = [int][math]::Max(1, [math]::Ceiling($resizeCover / 60))
    $resizeShotCount = [int][math]::Min(60, [math]::Ceiling($resizeCover / $resizeShotEvery))
}
$tm = [regex]::Match($DiffTiles, '^(\d{1,2})x(\d{1,2})$')
if (-not $tm.Success -or [int]$tm.Groups[1].Value -lt 1 -or [int]$tm.Groups[2].Value -lt 1 -or [int]$tm.Groups[1].Value -gt 16 -or [int]$tm.Groups[2].Value -gt 16) { Fail "-DiffTiles looks like 4x3 (1 to 16 each, got '$DiffTiles')" }
$diffTilesX = [int]$tm.Groups[1].Value; $diffTilesY = [int]$tm.Groups[2].Value
foreach ($ds in $DiffIgnore) { if ($ds -notmatch '^\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*\d+\s*$') { Fail "-DiffIgnore entries look like x,y,width,height (got '$ds')" } }
$diffIgnore = @(ConvertTo-IgnoreRects $DiffIgnore)
$matched = -not $rustOnlyFlags

# ---- pairs ---------------------------------------------------------------------------------------------------
$pairs = New-Object System.Collections.Generic.List[object]
foreach ($w in $Workload) {
    $why = $null
    if ($matrix.GalleryIncomparable.ContainsKey($w)) { $why = [string]$matrix.GalleryIncomparable[$w] }
    $pairs.Add([pscustomobject]@{
        Id = $w; Group = 'gallery'; CsKey = 'Horizon.Testing'; RsKey = 'gallery2d'; Project = $testingProj
        CsArgs = @($w); RsArgs = @('--scene', $w, '--resolution', $Resolution)
        CsQuitFlag = $false; RsQuitFlag = $true; Mode = 'game'; Window = $(if ($sides -contains 'CSharp') { '1600x900' } else { $Resolution })
        Comparable = $(if ($why) { 'incomparable' } else { 'candidate' }); Notes = $why })
}
foreach ($s in $Sample) {
    $row = $matrix.Samples | Where-Object { $_.Id -eq $s } | Select-Object -First 1
    $pairs.Add([pscustomobject]@{
        Id = $s; Group = 'sample'; CsKey = [string]$row.CSharpExe; RsKey = [string]$row.RustExample; Project = (Join-Path $CSharpRoot ([string]$row.Project))
        CsArgs = @($row.Args); RsArgs = @($row.Args)
        CsQuitFlag = [bool]$row.CSharpQuitFlag; RsQuitFlag = [bool]$row.RustQuitFlag; Mode = [string]$row.Mode; Window = [string]$row.Window
        Comparable = [string]$row.Comparable; Notes = [string]$row.Notes })
}
if ($Bound -eq 'QuitFlag') {
    foreach ($p in $pairs) {
        if (($sides -contains 'CSharp' -and -not $p.CsQuitFlag) -or ($sides -contains 'Rust' -and -not $p.RsQuitFlag)) {
            Fail "-Bound QuitFlag: pair '$($p.Id)' has no --quit-after on every side asked for (see matrix.psd1); use Script or Kill."
        }
    }
}

# ---- executables ---------------------------------------------------------------------------------------------
$allSides = @($sides)
if ($RustBaselineExe) { $allSides += 'RustBaseline' }
function Get-RustPath([string]$Key, [string]$SideName, [bool]$Alloc) {
    if ($Key -eq 'gallery2d') {
        if ($Alloc) { return (Join-Path $cargoAllocTarget 'release\examples\gallery2d.exe') }
        if ($SideName -eq 'RustBaseline') { return $RustBaselineExe }
        if ($RustExe) { return [System.IO.Path]::GetFullPath($RustExe) }
    } elseif ($RustSampleDir) {
        return (Join-Path ([System.IO.Path]::GetFullPath($RustSampleDir)) "$Key.exe")
    }
    return (Join-Path $cargoTarget "release\examples\$Key.exe")
}
# $ExeName is the assembly name when it is not the project's: the checks overlay is the project Horizon.Testing.Checks2D
# but its assembly must be named Horizon.Testing (InternalsVisibleTo), so its program is Horizon.Testing.exe in its own folder.
function Get-CSharpPath([string]$Key, [string]$ExeName = '') {
    if (-not $ExeName) { $ExeName = $Key }
    if (($Key -eq 'Horizon.Testing' -or $Key -eq 'Horizon.Testing.Checks2D') -and $CSharpExe) { return [System.IO.Path]::GetFullPath($CSharpExe) }
    if ($CSharpSampleBinRoot -and $Key -ne 'Horizon.Testing' -and $Key -ne 'Horizon.Testing.Checks2D') {
        $overrideExe = Join-Path ([System.IO.Path]::GetFullPath($CSharpSampleBinRoot)) "$Key\release\$ExeName.exe"
        if (Test-Path -LiteralPath $overrideExe) { return $overrideExe }
    }
    $planned = Join-Path $csArtifacts "bin\$Key\release\$ExeName.exe"
    $root = Join-Path $csArtifacts "bin\$Key"
    if (-not (Test-Path -LiteralPath $planned) -and (Test-Path -LiteralPath $root)) {
        $found = Get-ChildItem -LiteralPath $root -Recurse -Filter "$ExeName.exe" -File -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match '\\release' } | Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    return $planned
}

# Variables this script owns for a child; every other inherited one is only recorded.
$managedEnv = @('HORIZON_VSYNC', 'HORIZON_LOG_LOOPS', 'HORIZON_LOG_ALLOCATIONS', 'HORIZON_SCREENSHOT', 'HORIZON_QUIT_AFTER',
    'HORIZON_INPUT_SCRIPT', 'HORIZON_AUDIO', 'HORIZON_GAME_SCENE', 'HORIZON_GPU_DIAGNOSTICS', 'HORIZON_EDITOR_BRIDGE',
    'HORIZON_GPU_TEST', 'HORIZON_DESKTOP_TRACE', 'WGPU_BACKEND',
    'APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'HOME', 'TEMP', 'TMP')

function New-RunSpec($Pair, [string]$SideName, [string]$Kind, [int]$Rep) {
    $isRust = ($SideName -ne 'CSharp')
    $name = ('{0}-{1}-{2}-r{3}' -f $Pair.Id, $SideName.ToLowerInvariant(), $Kind, $Rep)
    $dir = Join-Path $runDir $name
    $stateRoaming = Join-Path $dir 'state\Roaming'
    $stateLocal = Join-Path $dir 'state\Local'
    $stateProfile = Join-Path $dir 'state\Profile'
    $envMap = [ordered]@{}
    foreach ($k in $managedEnv) { $envMap[$k] = $null }
    $envMap['APPDATA'] = $stateRoaming
    $envMap['LOCALAPPDATA'] = $stateLocal
    $envMap['USERPROFILE'] = $stateProfile
    $envMap['HOME'] = $stateProfile
    $envMap['TEMP'] = $stateProfile
    $envMap['TMP'] = $stateProfile
    if ($DesktopTrace) { $envMap['HORIZON_DESKTOP_TRACE'] = '1' }
    if ($isRust -and $RustBackend -ne 'inherit') {
        $envMap['HORIZON_GPU_TEST'] = '1'
        if ($RustBackend -ne 'default') { $envMap['WGPU_BACKEND'] = $RustBackend }
    }
    $envMap['HORIZON_VSYNC'] = 'off'
    if (-not $AudioOn) { $envMap['HORIZON_AUDIO'] = 'off' }
    $isResize = ($Kind -eq 'resize' -or $Kind -eq 'resizeshot')
    if ($Kind -eq 'timing' -or $isResize) { $envMap['HORIZON_LOG_LOOPS'] = Num $LogLoopsSec }
    # Opt-in Rust GPU diagnostics: a stderr line once a second. Timing runs only, so captures and resize runs stay unperturbed.
    if ($GpuDiagnostics -and $isRust -and $Kind -eq 'timing') { $envMap['HORIZON_GPU_DIAGNOSTICS'] = '1' }
    if ($Kind -eq 'alloc') {
        $envMap['HORIZON_LOG_LOOPS'] = Num $LogLoopsSec
        $envMap['HORIZON_LOG_ALLOCATIONS'] = Num $LogLoopsSec
    }
    $shotSpec = $null
    if ($Kind -eq 'capture') {
        $shot = Join-Path $dir 'shot.png'
        $shotSpec = '{0}@{1}' -f $shot, (Num $CaptureAtSec)
        if ($ShotCount -gt 1) { $shotSpec += ('+{0}x{1}' -f $ShotCount, (Num $ShotEvery)) }
        $envMap['HORIZON_SCREENSHOT'] = $shotSpec
    }
    if ($Kind -eq 'resizeshot') {
        # A series from 3 s on, so the pictures written after each confirmed size can be found by file time.
        $shotSpec = '{0}@3+{1}x{2}' -f (Join-Path $dir 'shot.png'), $resizeShotCount, (Num $resizeShotEvery)
        $envMap['HORIZON_SCREENSHOT'] = $shotSpec
    }
    if ($isRust) { $runArgs = @($Pair.RsArgs) } else { $runArgs = @($Pair.CsArgs) }
    $scriptFile = ''
    $boundedBy = $Bound
    if ($isResize) {
        # No input script and no quit flag: either would keep an idle program busy. The driver closes the window.
        $boundedBy = 'window-close'
    } else {
        if ($Bound -eq 'Script' -or $InputScript) {
            $scriptFile = Join-Path $dir 'input.txt'
            $envMap['HORIZON_INPUT_SCRIPT'] = $scriptFile
        }
        if ($Bound -eq 'Script') {
            if ($isRust -and $Pair.Group -eq 'gallery') { $runArgs += @('--quit-after', (Num ($DurationSec + 5))) }
        } elseif ($Bound -eq 'QuitFlag') {
            $runArgs += @('--quit-after', (Num $DurationSec))
        }
    }
    if ($isRust) {
        if ($Pair.Group -eq 'gallery') {
            if ($SpriteCount -gt 0) { $runArgs += @('--sprite-count', "$SpriteCount") }
            if ($Seed -ne '') { $runArgs += @('--seed', $Seed) }
            if ($UiCache -ne '') { $runArgs += @('--ui-cache', $UiCache) }
        }
        $exe = Get-RustPath $Pair.RsKey $SideName ($Kind -eq 'alloc-check')
        $work = $dir
    } else {
        $exe = Get-CSharpPath $Pair.CsKey
        $work = $dir
    }
    return [pscustomobject]@{
        Name = $name; Side = $SideName; Pair = $Pair; Kind = $Kind; Rep = $Rep; Dir = $dir; Exe = $exe; Args = $runArgs
        ArgString = (($runArgs | ForEach-Object { Quote-Arg ([string]$_) }) -join ' '); WorkDir = $work; Env = $envMap
        ScriptFile = $scriptFile; ShotPath = $(if ($Kind -eq 'capture' -or $Kind -eq 'resizeshot') { Join-Path $dir 'shot.png' } else { '' }); BoundedBy = $boundedBy
    }
}

# ---- run list (sides interleaved inside each repetition so drift lands on all of them) --------------------------
$specs = New-Object System.Collections.Generic.List[object]
if ($stages.Contains('Timing')) {
    for ($r = 1; $r -le $Repetitions; $r++) { foreach ($p in $pairs) { foreach ($sd in $allSides) { $specs.Add((New-RunSpec $p $sd 'timing' $r)) } } }
}
if ($stages.Contains('Capture')) {
    foreach ($p in $pairs) { foreach ($sd in $allSides) { $specs.Add((New-RunSpec $p $sd 'capture' 1)) } }
}
if ($stages.Contains('Allocation')) {
    foreach ($p in $pairs) {
        if ($p.Group -ne 'gallery' -or $sides -notcontains 'CSharp') { continue }
        $specs.Add((New-RunSpec $p 'CSharp' 'alloc' 1))
    }
}
if ($stages.Contains('Resize')) {
    # Same sizes in the same order on every side. The older Rust build (-RustBaselineExe) is not part of this stage.
    foreach ($p in $pairs) {
        foreach ($sd in $sides) { $specs.Add((New-RunSpec $p $sd 'resize' 1)) }
        if ($ResizeCaptures) { foreach ($sd in $sides) { $specs.Add((New-RunSpec $p $sd 'resizeshot' 1)) } }
    }
}
$checkSpecs = New-Object System.Collections.Generic.List[object]
function New-CheckSpec([string]$SideName, [string]$Label, [string]$Exe, [string[]]$CheckArgs, [hashtable]$Extra, [string]$Json, [int]$Timeout) {
    $dir = Join-Path $runDir $Label
    $envMap = [ordered]@{}
    foreach ($k in $managedEnv) { $envMap[$k] = $null }
    $envMap['HORIZON_VSYNC'] = 'off'
    if (-not $AudioOn) { $envMap['HORIZON_AUDIO'] = 'off' }
    return [pscustomobject]@{ Name = $Label; Side = $SideName; Dir = $dir; Exe = $Exe; Args = $CheckArgs; ArgString = (($CheckArgs | ForEach-Object { Quote-Arg ([string]$_) }) -join ' ')
        Env = $envMap; Json = $Json; Timeout = $Timeout; Work = $dir }
}
# C# checks: only the allowlisted 2D scenes, through the overlay harness (see CHECKS in the help). The catalog is read
# at run time so a scene that is in neither list of matrix.psd1 is shown, not run.
$csChecksRun = $stages.Contains('Checks') -and ($sides -contains 'CSharp')
$csAllow = @($matrix.CSharpChecks2D)
if ($csChecksRun) {
    if ($csAllow.Count -eq 0) { Fail 'matrix.psd1 CSharpChecks2D is empty' }
    $unknownAllow = @($csAllow | Where-Object { $checkIdsCs -notcontains $_ })
    if ($unknownAllow.Count -gt 0) { Fail "matrix.psd1 CSharpChecks2D names scenes that are not Checks-level ids in the C# catalog: $($unknownAllow -join ', ')" }
    $deniedAllow = @($csAllow | Where-Object { $matrix.CSharpChecks2DExcluded.ContainsKey($_) })
    if ($deniedAllow.Count -gt 0) { Fail "matrix.psd1 lists these both as allowed and excluded: $($deniedAllow -join ', ')" }
    if (-not (Test-Path -LiteralPath $checksProj)) { Fail "missing the check harness project $checksProj" }
}
$csChecksNotRun = @($checkIdsCs | Where-Object { $csAllow -notcontains $_ })
if ($stages.Contains('Checks')) {
    if ($csChecksRun) {
        $exe = Get-CSharpPath 'Horizon.Testing.Checks2D' 'Horizon.Testing'
        $d = Join-Path $runDir 'checks-csharp'
        $checkSpecs.Add((New-CheckSpec 'CSharp' 'checks-csharp' $exe @('--allow', ($csAllow -join ','), '--report', (Join-Path $d 'report.txt'), '--report-json', (Join-Path $d 'report.json')) @{} (Join-Path $d 'report.json') $CheckRunTimeoutSec))
        $checkSpecs[$checkSpecs.Count - 1].Work = Split-Path -Parent $exe
        $checkSpecs[$checkSpecs.Count - 1] | Add-Member -NotePropertyName ExpectedIds -NotePropertyValue @($csAllow)
    }
    if ($sides -contains 'Rust') {
        $d = Join-Path $runDir 'checks-rust'
        $checkSpecs.Add((New-CheckSpec 'Rust' 'checks-rust' (Get-RustPath 'gallery2d' 'Rust' $false) @('--checks', '--report', (Join-Path $d 'report.txt'), '--report-json', (Join-Path $d 'report.json'), '--check-timeout', "$CheckTimeoutSec") @{} (Join-Path $d 'report.json') $CheckRunTimeoutSec))
        $checkSpecs[$checkSpecs.Count - 1] | Add-Member -NotePropertyName ExpectedIds -NotePropertyValue @($checkIdsRs)
    }
}
if ($stages.Contains('Allocation') -and $sides -contains 'Rust') {
    foreach ($cid in @($matrix.RustAllocationChecks)) {
        $label = "alloc-rust-$cid"
        $d = Join-Path $runDir $label
        $checkSpecs.Add((New-CheckSpec 'Rust' $label (Get-RustPath 'gallery2d' 'Rust' $true) @('--check', $cid, '--report-json', (Join-Path $d 'report.json'), '--check-timeout', "$CheckTimeoutSec") @{} (Join-Path $d 'report.json') $CheckRunTimeoutSec))
        $checkSpecs[$checkSpecs.Count - 1] | Add-Member -NotePropertyName AllocationCheck -NotePropertyValue $true
        $checkSpecs[$checkSpecs.Count - 1] | Add-Member -NotePropertyName ExpectedIds -NotePropertyValue @($cid)
    }
}
$testFilterText = ''
$testArgs = @()
$discoverArgs = @()
$discoverAllArgs = @()
$testReviewed = @()
$testIncluded = @()
$testArtifactsUsed = $csTestArtifacts
$testBinary = $null
if ($stages.Contains('Tests') -or $stages.Contains('Discover')) {
    $reviewFile = Join-Path $scriptDir ('compare-2d\' + [string]$matrix.CSharpTestClassesFile)
    if (-not (Test-Path -LiteralPath $reviewFile)) { Fail "missing the test review file $reviewFile" }
    $testReviewed = @(Import-Csv -LiteralPath $reviewFile)
    $testIncluded = @($testReviewed | Where-Object { $_.decision -eq 'include' } | ForEach-Object { [string]$_.class }) + @($matrix.CSharpTestMethods)
    if ($testIncluded.Count -eq 0) { Fail "the review file $reviewFile includes no test class" }
    if ($TestFilter) { $testFilterText = $TestFilter }
    else {
        # A class entry ends with a dot so that Ease does not also select EaseExtra.
        $filterEntries = @($testReviewed | Where-Object { $_.decision -eq 'include' } | ForEach-Object { 'FullyQualifiedName~' + $_.class + '.' }) + @($matrix.CSharpTestMethods | ForEach-Object { "FullyQualifiedName~$_" })
        $testFilterText = ($filterEntries -join '|')
    }
    if ($TestArtifactsPath) {
        $testArtifactsUsed = [System.IO.Path]::GetFullPath($TestArtifactsPath).TrimEnd('\')
        $testDll = Join-Path $testArtifactsUsed 'bin\Horizon.Tests\release\Horizon.Tests.dll'
        if (-not (Test-Path -LiteralPath $testDll)) { Fail "-TestArtifactsPath $testArtifactsUsed holds no bin\Horizon.Tests\release\Horizon.Tests.dll" }
    }
    $reuse = @(); if ($TestArtifactsPath) { $reuse = @('--no-build', '--no-restore') }
    # Discovery lists what the filter selects. Without -TestArtifactsPath, dotnet test --list-tests builds the project, which
    # compiles the 3D code too, but executes no test.
    $common = @('test', (Quote-Arg $testsProj), '-c', 'Release', '--artifacts-path', (Quote-Arg $testArtifactsUsed), '--disable-build-servers') + $reuse + @(
        (Quote-Arg "-p:RestoreConfigFile=$offlineConfig"), '-p:NuGetAudit=false', "-maxcpucount:$MaxCpu", '-nologo', '-v:minimal')
    $discoverArgs = $common + @('--list-tests', '--filter', ('"' + $testFilterText + '"'))
    $discoverAllArgs = $common + @('--list-tests')
}
if ($stages.Contains('Tests')) {
    $testResultsDir = Join-Path $runDir 'tests'
    $reuse = @(); if ($TestArtifactsPath) { $reuse = @('--no-build', '--no-restore') }
    $testArgs = @('test', (Quote-Arg $testsProj), '-c', 'Release', '--artifacts-path', (Quote-Arg $testArtifactsUsed), '--disable-build-servers') + $reuse + @(
        (Quote-Arg "-p:RestoreConfigFile=$offlineConfig"), '-p:NuGetAudit=false', "-maxcpucount:$MaxCpu", '-nologo', '--filter', ('"' + $testFilterText + '"'),
        '--results-directory', (Quote-Arg $testResultsDir), '--logger', '"trx;LogFileName=tests-2d.trx"', '--blame-hang-timeout', '5m')
}

# ---- plan ----------------------------------------------------------------------------------------------------
Write-Host "compare-2d plan ($(if ($Execute) { 'EXECUTE' } else { 'plan only, nothing is run' }))"
Write-Host "  rust root     $RustRoot"
Write-Host "  csharp root   $CSharpRoot"
Write-Host "  output root   $OutputRoot  (run id $runId)"
Write-Host "  stages        $($stages -join ', ')    sides  $($allSides -join ', ')    matched=$matched    bound=$Bound"
Write-Host "  pairs         $(($pairs | ForEach-Object { "$($_.Id) [$($_.Group), $($_.Comparable), $($_.Mode)]" }) -join '; ')"
Write-Host "  catalogs      $($sharedIds.Count) shared gallery ids; only in C#: $($onlyCs -join ', '); only in Rust: $($onlyRs -join ', ')"
Write-Host "  check scenes  C# $($checkIdsCs.Count), Rust $($checkIdsRs.Count); not in Rust: $((@($checkIdsCs | Where-Object { $checkIdsRs -notcontains $_ })) -join ', '); not in C#: $((@($checkIdsRs | Where-Object { $checkIdsCs -notcontains $_ })) -join ', ')"
Write-Host "  conditions    $(Num $DurationSec) s requested, loop log every $(Num $LogLoopsSec) s, $WarmupIntervals interval(s) dropped, vsync off, audio $(if ($AudioOn) { 'on' } else { 'off' }), Release"
$needRustBuild = ($sides -contains 'Rust') -and ($pairs.Count -gt 0 -or $checkSpecs.Count -gt 0)
$needCsBuild = ($sides -contains 'CSharp') -and ($pairs.Count -gt 0 -or $csChecksRun)
if ($Build -or -not $Execute) {
    if ($needRustBuild -and -not ($RustExe -and $Sample.Count -eq 0)) {
        $ex = @(); foreach ($k in (@($pairs | ForEach-Object { $_.RsKey }) + $(if ($stages.Contains('Checks')) { 'gallery2d' } else { @() })) | Select-Object -Unique) { $ex += @('--example', $k) }
        Write-Host "  build rust    cargo build --release --offline $(if (-not $AllowLockUpdate) { '--locked ' })$($ex -join ' ')   [CARGO_TARGET_DIR=$cargoTarget, cwd $RustRoot]"
    }
    if ($stages.Contains('Allocation') -and ($sides -contains 'Rust')) {
        Write-Host "  build rust+a  cargo build --release --offline $(if (-not $AllowLockUpdate) { '--locked ' })--features allocation-counts --example gallery2d   [CARGO_TARGET_DIR=$cargoAllocTarget]"
    }
    if ($needCsBuild) {
        $csProjects = @(); if ($pairs | Where-Object { $_.Group -eq 'gallery' }) { $csProjects += $testingProj }
        if ($csChecksRun) { $csProjects += $checksProj }
        foreach ($p in ($pairs | Where-Object { $_.Group -eq 'sample' })) { $csProjects += $p.Project }
        foreach ($proj in ($csProjects | Select-Object -Unique)) {
            Write-Host "  build csharp  dotnet build $proj -c Release --artifacts-path $csArtifacts --disable-build-servers -p:RestoreConfigFile=$offlineConfig -p:NuGetAudit=false -maxcpucount:$MaxCpu -nologo -v:minimal   [cwd $CSharpRoot]"
        }
    }
}
foreach ($s in $specs) {
    $set = ($s.Env.GetEnumerator() | Where-Object { $_.Value } | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' '
    Write-Host ("  run {0,-40} {1} {2}" -f $s.Name, $s.Exe, $s.ArgString)
    Write-Host ("      env {0}   (other managed HORIZON_* cleared)   cwd {1}   bound {2}" -f $set, $s.WorkDir, $s.BoundedBy)
}
foreach ($c in $checkSpecs) {
    Write-Host ("  run {0,-40} {1} {2}   [timeout {3} s, cwd {4}]" -f $c.Name, $c.Exe, $c.ArgString, $c.Timeout, $c.Work)
}
if ($stages.Contains('Discover') -or $stages.Contains('Tests')) {
    Write-Host ("  test build    {0}" -f $(if ($TestArtifactsPath) { "reused, --no-build --no-restore, artifacts $testArtifactsUsed" } else { "built by dotnet test into $testArtifactsUsed" }))
    Write-Host ("  test review   {0} classes reviewed ({1} included, {2} by method, {3} excluded), {4} filter entries" -f $testReviewed.Count, @($testReviewed | Where-Object { $_.decision -eq 'include' }).Count, @($testReviewed | Where-Object { $_.decision -eq 'methods' }).Count, @($testReviewed | Where-Object { $_.decision -eq 'exclude' }).Count, $testIncluded.Count)
    Write-Host "  discovery all dotnet $($discoverAllArgs -join ' ')   [the whole test project listed once, to check the review file against it]"
}
if ($stages.Contains('Discover') -or $stages.Contains('Tests')) { Write-Host "  discovery     dotnet $($discoverArgs -join ' ')   [cwd $CSharpRoot, timeout $TestTimeoutSec s; lists tests, runs none; a problem stops the Tests stage]" }
if ($stages.Contains('Tests')) { Write-Host "  tests         dotnet $($testArgs -join ' ')   [cwd $CSharpRoot, timeout $TestTimeoutSec s]" }
if ($csChecksRun) {
    Write-Host "  checks        C# 2D allowlist ($($csAllow.Count)): $($csAllow -join ', ')   [via the overlay harness $checksProj]"
    $notRunText = @()
    foreach ($id in $csChecksNotRun) {
        if ($matrix.CSharpChecks2DExcluded.ContainsKey($id)) { $notRunText += ($id + ' (' + $matrix.CSharpChecks2DExcluded[$id] + ')') } else { $notRunText += ($id + ' (in neither list of matrix.psd1)') }
    }
    Write-Host ("                not run on the C# side ({0}): {1}" -f $csChecksNotRun.Count, ($notRunText -join '; '))
}
if ($stages.Contains('Resize')) {
    Write-Host ("  resize        window driver on each run's own window only: idle {0} s, then client sizes {1} (each: confirm up to {2} s, settle {3} s), final idle {4} s, then WM_CLOSE; window wait {5} s, close grace {6} s" -f (Num $ResizeIdleSec), (($resizeSizes | ForEach-Object { "$($_[0])x$($_[1])" }) -join ', '), (Num $ResizeConfirmSec), (Num $ResizeSettleSec), (Num $ResizeFinalIdleSec), (Num $ResizeWindowWaitSec), (Num $ResizeCloseGraceSec))
    Write-Host '                no input, no title matching, no other window; window-reported client size is feedback, not frame latency. Pairs in game mode render continuously, so their idle phases are not idle.'
}
if ($GpuDiagnostics) { Write-Host '  gpu diag      HORIZON_GPU_DIAGNOSTICS=1 on Rust timing runs: [Gpu] queue_ms and allocator_bytes, reported apart from C# GPU figures, never as a ratio.' }
if ($stages.Contains('Capture') -and -not $NoImageDiff -and $sides.Count -eq 2) { Write-Host "  images        same-size C# and Rust pictures are diffed (tiles ${diffTilesX}x${diffTilesY}, ignore: $(if ($DiffIgnore.Count) { $DiffIgnore -join ' ; ' } else { 'none' }), diff x$DiffAmplify); no threshold is applied" }
if ($Baseline) { Write-Host "  baseline      $Baseline" }
if (-not $Execute) { Write-Host 'Re-run with -Execute (and -Build unless prebuilt exes are given) to run this.'; exit 0 }

# ---- tools ---------------------------------------------------------------------------------------------------
function Find-Tool([string]$Name, [string[]]$ExtraDirs) {
    $c = Get-Command $Name -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($c) { return $c.Source }
    foreach ($d in $ExtraDirs) {
        if (-not $d) { continue }
        $p = Join-Path $d "$Name.exe"
        if (Test-Path -LiteralPath $p) { return $p }
    }
    return $null
}
$homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { [Environment]::GetFolderPath('UserProfile') }
$cargoDirs = @($(if ($env:CARGO_HOME) { Join-Path $env:CARGO_HOME 'bin' }), (Join-Path $homeDir '.cargo\bin'))
$cargo = Find-Tool 'cargo' $cargoDirs
$rustc = Find-Tool 'rustc' $cargoDirs
$dotnet = Find-Tool 'dotnet' @("$env:ProgramFiles\dotnet")

New-Item -ItemType Directory -Force -Path $OutputRoot | Out-Null
New-Item -ItemType Directory -Force -Path $runDir | Out-Null
$ownedPids = New-Object System.Collections.Generic.List[int]
$failures = New-Object System.Collections.Generic.List[object]
$unavailable = New-Object System.Collections.Generic.List[object]
function Add-Failure([string]$StageName, [string]$Run, [string]$Kind, [string]$Detail) {
    $failures.Add([pscustomobject]@{ stage = $StageName; run = $Run; kind = $Kind; detail = $Detail })
    Write-Host "[FAIL] $Run ($Kind): $Detail"
}
function Add-Unavailable([string]$StageName, [string]$Run, [string]$What, [string]$Why) {
    $unavailable.Add([pscustomobject]@{ stage = $StageName; run = $Run; what = $What; reason = $Why })
}

function Stop-Owned([int]$ProcessId) {
    # Only a pid this script started; /T takes that process's own children with it, nothing else.
    if ($ownedPids -notcontains $ProcessId) { return }
    & taskkill.exe /PID $ProcessId /T /F *> $null
}

function Get-GpuDedicatedMB([int]$ProcessId) {
    try {
        $c = Get-Counter -Counter '\GPU Process Memory(*)\Dedicated Usage' -ErrorAction Stop
        $sum = 0.0
        $seen = $false
        foreach ($sample in $c.CounterSamples) {
            if ($sample.InstanceName -like "pid_${ProcessId}_*") { $sum += $sample.CookedValue; $seen = $true }
        }
        if ($seen) { return [math]::Round($sum / 1MB, 1) }
        return $null
    } catch { return $null }
}

# Starts a process with redirected output, waits (bounded), samples it, and leaves nothing of it behind.
# KillIsExpected: reaching TimeoutSec is the planned end (Bound=Kill), not a failure.
function Invoke-Owned {
    param([string]$Exe, [string]$ArgString, [string]$WorkDir, $EnvMap, [string]$OutDir, [double]$TimeoutSec,
          [double]$Sample = 0, [bool]$Gpu = $false, [string[]]$ExtraPath = @(), [bool]$KillIsExpected = $false,
          [scriptblock]$OnPoll = $null, $PollState = $null, [int]$PollMs = 200)
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    foreach ($isoKey in @('APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'HOME', 'TEMP', 'TMP')) {
        if ($EnvMap -and $EnvMap.Contains($isoKey) -and $EnvMap[$isoKey]) {
            New-Item -ItemType Directory -Force -Path ([string]$EnvMap[$isoKey]) | Out-Null
        }
    }
    $outLog = Join-Path $OutDir 'stdout.log'
    $errLog = Join-Path $OutDir 'stderr.log'
    $savedEnv = @{}
    $savedPath = $env:PATH
    $p = $null
    $timedOut = $false
    $samples = New-Object System.Collections.Generic.List[object]
    $gpuPeak = $null
    $note = New-Object System.Collections.Generic.List[string]
    try {
        if ($EnvMap) {
            foreach ($k in @($EnvMap.Keys)) {
                $savedEnv[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
                $v = $EnvMap[$k]
                if ($v) { [Environment]::SetEnvironmentVariable($k, [string]$v, 'Process') } else { [Environment]::SetEnvironmentVariable($k, $null, 'Process') }
            }
        }
        foreach ($d in $ExtraPath) { if ($d -and (Test-Path -LiteralPath $d)) { $env:PATH = "$d;$env:PATH" } }
        $start = @{ FilePath = $Exe; WorkingDirectory = $WorkDir; RedirectStandardOutput = $outLog; RedirectStandardError = $errLog; PassThru = $true }
        if ($ArgString) { $start['ArgumentList'] = $ArgString }
        $p = Start-Process @start
        $null = $p.Handle   # keeps the handle so ExitCode and times are readable on Windows PowerShell 5.1
        $ownedPids.Add($p.Id)
    } finally {
        $env:PATH = $savedPath
        foreach ($k in $savedEnv.Keys) { [Environment]::SetEnvironmentVariable($k, $savedEnv[$k], 'Process') }
    }
    try {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $next = 0.0
        $stoppedByHook = $false
        while (-not $p.HasExited) {
            if ($sw.Elapsed.TotalSeconds -ge $TimeoutSec) { $timedOut = $true; break }
            if ($Sample -gt 0 -and $sw.Elapsed.TotalSeconds -ge $next) {
                $next = $sw.Elapsed.TotalSeconds + $Sample
                try {
                    $p.Refresh()
                    $samples.Add([pscustomobject]@{ Ws = $p.WorkingSet64; Priv = $p.PrivateMemorySize64; PeakWs = $p.PeakWorkingSet64; Cpu = $p.TotalProcessorTime.TotalSeconds })
                } catch { }
                if ($Gpu) {
                    $g = Get-GpuDedicatedMB $p.Id
                    if ($null -ne $g -and ($null -eq $gpuPeak -or $g -gt $gpuPeak)) { $gpuPeak = $g }
                }
            }
            if ($OnPoll) {
                # The window driver. Its state says when to stop; an error in it stops the run, it never goes on blind.
                try { $null = & $OnPoll $PollState $p $sw.Elapsed.TotalSeconds }
                catch { $PollState.Stop = $true; $PollState.StopReason = "driver-error: $($_.Exception.Message)" }
                if ($PollState.Stop) { $stoppedByHook = $true; break }
            }
            Start-Sleep -Milliseconds $PollMs
        }
        $killed = $false
        if ($stoppedByHook) {
            Stop-Owned $p.Id
            $null = $p.WaitForExit(10000)
            $note.Add("stopped by the runner (its own pid): $($PollState.StopReason)")
        } elseif ($timedOut) {
            Stop-Owned $p.Id
            $null = $p.WaitForExit(10000)
            if ($KillIsExpected) { $killed = $true; $timedOut = $false; $note.Add('stopped by the runner at the requested duration (Bound=Kill)') }
            else { $note.Add("killed after the $(Num $TimeoutSec) s hard timeout") }
        } else {
            $p.WaitForExit()
        }
        $wall = $null
        try { $wall = ($p.ExitTime - $p.StartTime).TotalSeconds } catch { $note.Add('process times unreadable, wall from stopwatch') }
        if ($null -eq $wall) { $wall = $sw.Elapsed.TotalSeconds }
        $code = $null
        try { $code = $p.ExitCode } catch { }
        return [pscustomobject]@{
            Code = $code; TimedOut = $timedOut; Killed = $killed; StoppedByHook = $stoppedByHook; WallSec = $wall; WatchSec = $sw.Elapsed.TotalSeconds; Pid = $p.Id
            OutLog = $outLog; ErrLog = $errLog; Samples = $samples; GpuPeakMB = $gpuPeak; Notes = $note
        }
    } finally {
        if ($p -and -not $p.HasExited) { Stop-Owned $p.Id }
    }
}

function Invoke-Quick([string]$Exe, [string]$ArgString, [string]$WorkDir, [int]$TimeoutSec = 120, $EnvMap = $null) {
    $r = Invoke-Owned -Exe $Exe -ArgString $ArgString -WorkDir $WorkDir -EnvMap $EnvMap -OutDir (Join-Path $OutputRoot 'tmp') -TimeoutSec $TimeoutSec -ExtraPath $cargoDirs
    return [pscustomobject]@{ Code = $r.Code; Out = (Read-LogText $r.OutLog).Trim(); TimedOut = $r.TimedOut }
}

# ---- environment for the child dotnet: nothing lands in the user profile ----------------------------------------
$nugetPackages = if ($NuGetSource) { $NuGetSource } elseif ($env:NUGET_PACKAGES) { $env:NUGET_PACKAGES } else { Join-Path $homeDir '.nuget\packages' }
$dotnetEnv = [ordered]@{
    DOTNET_CLI_HOME = (Join-Path $OutputRoot 'dotnet-home'); NUGET_PACKAGES = $nugetPackages
    NUGET_HTTP_CACHE_PATH = (Join-Path $OutputRoot 'nuget-cache'); NUGET_PLUGINS_CACHE_PATH = (Join-Path $OutputRoot 'nuget-plugins')
    DOTNET_CLI_TELEMETRY_OPTOUT = '1'; DOTNET_NOLOGO = '1'; DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
    HORIZON_EDITOR_BRIDGE = $null   # cleared for the child dotnet only: no build or test run auto-connects to an editor
}
function Write-OfflineConfig {
    if (-not (Test-Path -LiteralPath $nugetPackages)) { Fail "offline NuGet source not found: $nugetPackages (give -NuGetSource)" }
    $cfg = "<?xml version=`"1.0`" encoding=`"utf-8`"?>`r`n<configuration>`r`n  <packageSources>`r`n    <clear />`r`n    <add key=`"offline`" value=`"$nugetPackages`" />`r`n  </packageSources>`r`n</configuration>`r`n"
    [System.IO.File]::WriteAllText($offlineConfig, $cfg, $utf8)
}

# ---- preflight and hardware ----------------------------------------------------------------------------------
function Get-HostHardware {
    $h = [ordered]@{}
    try { $os = Get-CimInstance Win32_OperatingSystem; $h['os'] = "$($os.Caption) $($os.Version)" } catch { $h['os'] = $null }
    try {
        $cpu = @(Get-CimInstance Win32_Processor)
        $h['cpu'] = (($cpu | ForEach-Object { $_.Name.Trim() }) -join '; ')
        $h['cpuCores'] = ($cpu | Measure-Object NumberOfCores -Sum).Sum
        $h['cpuLogical'] = ($cpu | Measure-Object NumberOfLogicalProcessors -Sum).Sum
    } catch { $h['cpu'] = $null }
    try { $h['ramGB'] = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1) } catch { $h['ramGB'] = $null }
    try {
        $h['gpus'] = @(Get-CimInstance Win32_VideoController | ForEach-Object {
            [ordered]@{ name = $_.Name; driver = $_.DriverVersion; refreshHz = $_.CurrentRefreshRate
                desktop = "$($_.CurrentHorizontalResolution)x$($_.CurrentVerticalResolution)" } })
    } catch { $h['gpus'] = @() }
    $smi = Find-Tool 'nvidia-smi' @("$env:SystemRoot\System32")
    if ($smi) {
        $q = Invoke-Quick $smi '--query-gpu=name,driver_version,memory.total,memory.used --format=csv,noheader' $OutputRoot 30
        $h['nvidiaSmi'] = if ($q.Code -eq 0) { $q.Out } else { $null }
    } else { $h['nvidiaSmi'] = $null }
    try { $h['powerPlan'] = ((& powercfg.exe /getactivescheme) -join ' ').Trim() } catch { $h['powerPlan'] = $null }
    return $h
}
function Get-GitState([string]$Dir) {
    try {
        $git = Find-Tool 'git' @()
        if (-not $git) { return $null }
        $head = & $git -C $Dir rev-parse --short HEAD 2>$null
        $dirty = @(& $git -C $Dir status --porcelain -- . 2>$null).Count
        return "$head, $dirty changed path(s) under $Dir"
    } catch { return $null }
}

$usesRust = $needRustBuild -or $stages.Contains('Allocation')
$usesCs = $needCsBuild -or $stages.Contains('Tests') -or $stages.Contains('Discover')
$toolInfo = [ordered]@{}
if ($usesRust) {
    if (-not $cargo -and -not ($RustExe -and $Sample.Count -eq 0 -and -not $stages.Contains('Allocation'))) { Fail "cargo not found on PATH or in $($cargoDirs -join ', ')" }
    if ($cargo) { $toolInfo['cargo'] = (Invoke-Quick $cargo '--version' $RustRoot 30).Out }
    if ($rustc) { $toolInfo['rustc'] = ((Invoke-Quick $rustc '-vV' $RustRoot 30).Out -split "`r?`n" | Where-Object { $_ -match '^(rustc|host|release|LLVM)' }) -join '; ' }
    $toolInfo['rustGit'] = Get-GitState $RustRoot
}
if ($usesCs) {
    if (-not $dotnet) { Fail 'dotnet not found on PATH' }
    # global.json pins 11.0.100-rc.2.26504.105 (rollForward latestMajor, prerelease allowed): the SDK the build would use.
    $v = Invoke-Quick $dotnet '--version' $CSharpRoot 60 $dotnetEnv
    $toolInfo['dotnetSdk'] = if ($v.Code -eq 0) { $v.Out } else { "dotnet --version failed: $($v.Out)" }
    if ($v.Code -ne 0 -or $v.Out -notmatch '^11\.') { Fail "the C# side needs an 11.x SDK per global.json; dotnet --version in $CSharpRoot said: $($v.Out)" }
    $toolInfo['csharpGit'] = Get-GitState $CSharpRoot
    Write-OfflineConfig
}
$hardware = Get-HostHardware
$inheritedEnv = @(Get-ChildItem Env: | Where-Object { $_.Name -match '^(HORIZON_|DOTNET_|COMPlus_|WGPU_|RUST_|CARGO_|NUGET_)' } | ForEach-Object { "$($_.Name)=$($_.Value)" })
Write-Host "compare-2d: host $($hardware['cpu']) / $(($hardware['gpus'] | ForEach-Object { $_['name'] }) -join ', ')"
if ($inheritedEnv.Count -gt 0) { Write-Host "compare-2d: inherited variables that can change results (managed HORIZON_* are overridden per run): $($inheritedEnv -join ' ')" }

# ---- build ---------------------------------------------------------------------------------------------------
$buildResults = New-Object System.Collections.Generic.List[object]
function Invoke-Build([string]$Label, [string]$Exe, [string]$ArgString, [string]$WorkDir, $EnvMap, [string[]]$ExtraPath) {
    Write-Host "[build] ${Label}: $Exe $ArgString"
    $r = Invoke-Owned -Exe $Exe -ArgString $ArgString -WorkDir $WorkDir -EnvMap $EnvMap -OutDir (Join-Path $runDir "build-$Label") -TimeoutSec $BuildTimeoutSec -ExtraPath $ExtraPath
    $buildResults.Add([pscustomobject]@{ build = $Label; exitCode = $r.Code; timedOut = $r.TimedOut; seconds = [math]::Round($r.WallSec, 1); stdout = $r.OutLog; stderr = $r.ErrLog })
    Write-Host ("[build] {0} exit {1} in {2:N1}s" -f $Label, $r.Code, $r.WallSec)
    if ($r.Code -ne 0 -or $r.TimedOut) { Add-Failure 'Build' $Label 'build' "exit $($r.Code), see $($r.ErrLog)" ; return $false }
    return $true
}
$buildOk = $true
if ($Build) {
    $memOs = Get-CimInstance Win32_OperatingSystem
    $freePhysGiB = [math]::Round($memOs.FreePhysicalMemory / 1MB, 2)
    $freeVirtGiB = [math]::Round($memOs.FreeVirtualMemory / 1MB, 2)
    Write-Host ("compare-2d: pre-build memory check: free physical {0} GiB, free virtual {1} GiB" -f $freePhysGiB, $freeVirtGiB)
    if ($freePhysGiB -lt 4.0 -or $freeVirtGiB -lt 4.0) {
        Fail "free memory below 4 GiB before build (physical=$freePhysGiB GiB, virtual=$freeVirtGiB GiB); deferring build"
    }
    $lock = @(); if (-not $AllowLockUpdate) { $lock = @('--locked') }
    if ($needRustBuild -and -not ($RustExe -and $Sample.Count -eq 0)) {
        $keys = @($pairs | ForEach-Object { $_.RsKey }); if ($stages.Contains('Checks')) { $keys += 'gallery2d' }
        $a = @('build', '--release', '--offline') + $lock
        foreach ($k in ($keys | Select-Object -Unique)) { $a += @('--example', $k) }
        if (-not (Invoke-Build 'rust' $cargo ($a -join ' ') $RustRoot @{ CARGO_TARGET_DIR = $cargoTarget } $cargoDirs)) { $buildOk = $false }
    }
    if ($buildOk -and $stages.Contains('Allocation') -and ($sides -contains 'Rust')) {
        $a = @('build', '--release', '--offline') + $lock + @('--features', 'allocation-counts', '--example', 'gallery2d')
        if (-not (Invoke-Build 'rust-alloc' $cargo ($a -join ' ') $RustRoot @{ CARGO_TARGET_DIR = $cargoAllocTarget } $cargoDirs)) { $buildOk = $false }
    }
    if ($buildOk -and $needCsBuild) {
        $projects = @()
        if ($pairs | Where-Object { $_.Group -eq 'gallery' }) { $projects += $testingProj }
        if ($csChecksRun) { $projects += $checksProj }
        foreach ($p in ($pairs | Where-Object { $_.Group -eq 'sample' })) { $projects += $p.Project }
        foreach ($proj in ($projects | Select-Object -Unique)) {
            $label = 'csharp-' + [System.IO.Path]::GetFileNameWithoutExtension($proj)
            $a = @('build', (Quote-Arg $proj), '-c', 'Release', '--artifacts-path', (Quote-Arg $csArtifacts), '--disable-build-servers',
                (Quote-Arg "-p:RestoreConfigFile=$offlineConfig"), '-p:NuGetAudit=false', "-maxcpucount:$MaxCpu", '-nologo', '-v:minimal')
            if (-not (Invoke-Build $label $dotnet ($a -join ' ') $CSharpRoot $dotnetEnv @())) { $buildOk = $false; break }
        }
    }
}

if ($BuildOnly) {
    $bo = Join-Path $runDir 'build-only.json'
    $buildResults | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $bo -Encoding UTF8
    Write-Host ("compare-2d: build only, {0} build(s), {1} ok. Nothing was launched. {2}" -f $buildResults.Count, @($buildResults | Where-Object { $_.exitCode -eq 0 -and -not $_.timedOut }).Count, $bo)
    if ($buildOk) { exit 0 } else { exit 1 }
}

# ---- runs ----------------------------------------------------------------------------------------------------
$results = New-Object System.Collections.Generic.List[object]
$checkResults = New-Object System.Collections.Generic.List[object]
$testResult = $null

# Shared foreground rule: headed runs take the named Windows mutex so two agents never drive the live desktop at once.
$script:LiveDesktopMutexName = 'Local\HorizonPhase1LiveDesktop'
$script:LiveDesktopMutex = $null
function Enter-LiveDesktop([int]$WaitSec) {
    $m = New-Object System.Threading.Mutex($false, $script:LiveDesktopMutexName)
    $got = $false; $abandoned = $false
    try { $got = $m.WaitOne([TimeSpan]::FromSeconds($WaitSec)) }
    catch [System.Threading.AbandonedMutexException] { $got = $true; $abandoned = $true }
    if ($got) { $script:LiveDesktopMutex = $m } else { $m.Dispose() }
    [pscustomobject]@{ Acquired = $got; Abandoned = $abandoned }
}
function Exit-LiveDesktop {
    if ($script:LiveDesktopMutex) {
        try { $script:LiveDesktopMutex.ReleaseMutex() } catch { }
        $script:LiveDesktopMutex.Dispose()
        $script:LiveDesktopMutex = $null
    }
}

function Write-RunScript($Spec) {
    if (-not $Spec.ScriptFile) { return }
    $body = ''
    if ($InputScript) { $body = [System.IO.File]::ReadAllText($InputScript); if (-not $body.EndsWith("`n")) { $body += "`r`n" } }
    if ($Spec.BoundedBy -eq 'Script') { $body += ("{0} quit`r`n" -f (Num $DurationSec)) }
    [System.IO.File]::WriteAllText($Spec.ScriptFile, $body, $utf8)
}

function Invoke-Spec($s) {
    if ($s.Kind -eq 'resize' -or $s.Kind -eq 'resizeshot') { Invoke-ResizeSpec $s; return }
    $exe = $s.Exe
    if (-not (Test-Path -LiteralPath $exe)) {
        Add-Failure 'Run' $s.Name 'exe-missing' "$exe does not exist (use -Build or give -RustExe/-CSharpExe)"
        return
    }
    New-Item -ItemType Directory -Force -Path $s.Dir | Out-Null
    Write-RunScript $s
    $kill = ($s.BoundedBy -eq 'Kill')
    $timeout = if ($kill) { $DurationSec } else { $DurationSec + $TimeoutPaddingSec }
    Write-Host "[run ] $($s.Name)"
    $r = Invoke-Owned -Exe $exe -ArgString $s.ArgString -WorkDir $s.WorkDir -EnvMap $s.Env -OutDir $s.Dir -TimeoutSec $timeout `
        -Sample $SampleSec -Gpu ([bool]$GpuMemory) -KillIsExpected $kill
    $text = (Read-LogText $r.OutLog) + "`n" + (Read-LogText $r.ErrLog)
    $loops = @(Read-LoopLog $text $WarmupIntervals)
    $render = $loops | Where-Object { $_.Loop -eq 'Render' } | Select-Object -First 1
    $gpuMs = @($script:GpuRx.Matches($text) | ForEach-Object { ConvertTo-Double $_.Groups['ms'].Value } | Select-Object -Skip $WarmupIntervals)
    $devUsed = @($script:DevRx.Matches($text) | ForEach-Object { ConvertTo-Double $_.Groups['used'].Value } | Select-Object -Skip $WarmupIntervals)
    $selfWs = @($script:WsRx.Matches($text) | ForEach-Object { ConvertTo-Double $_.Groups['ws'].Value } | Select-Object -Skip $WarmupIntervals)
    $rustGpuPath = ([regex]::Match($text, '\[Engine\] GPU path[^\r\n]*')).Value
    $rustAdapterMatch = [regex]::Match($text, 'HORIZON_GPU_DEVICE\s+name="(?<name>[^"]*)"\s+backend=(?<backend>\S+)\s+type=(?<type>\S+)')
    $csGfxMatch = [regex]::Match($text, '\[Graphics\]\s+(?<backend>Vulkan\s+[\d.]+|DirectX\s+[\d.]+|D3D\d+\s*[\d.]*|OpenGL\s+[\d.]+)\s+on\s+(?<name>[^\r\n(]+)(?:\s*\((?<driver>[^)]*)\))?')
    $adapterLine = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Value } else { '' }
    $adapterName = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Groups['name'].Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Groups['name'].Value.Trim() } else { $null }
    $actualBackend = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Groups['backend'].Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Groups['backend'].Value } else { $null }
    $notes = New-Object System.Collections.Generic.List[string]
    foreach ($n in $r.Notes) { $notes.Add($n) }
    $gpuDiag = $null
    if ($s.Env['HORIZON_GPU_DIAGNOSTICS']) {
        # one sample a second, so the warm-up in seconds is the sample count to drop
        $gpuDiag = Read-GpuDiagnostics $text ([int][math]::Ceiling($WarmupIntervals * $LogLoopsSec))
        if ($gpuDiag.LinesSeen -eq 0) { Add-Unavailable 'GpuDiagnostics' $s.Name 'queue_ms and allocator_bytes' 'no [Gpu] line on stderr or stdout: this build may lack the diagnostic, or nothing rendered' }
        else {
            if ($gpuDiag.QueueMsSamples -eq 0) { Add-Unavailable 'GpuDiagnostics' $s.Name 'queue_ms' "no usable sample after warm-up ($($gpuDiag.QueueMsUnavailable) said unavailable)" }
            if ($gpuDiag.AllocatorSamples -eq 0) { Add-Unavailable 'GpuDiagnostics' $s.Name 'allocator_bytes' "no usable sample after warm-up ($($gpuDiag.AllocatorUnavailable) said unavailable)" }
        }
    }
    $isRustSide = ($s.Side -ne 'CSharp')
    $shots = @()
    if ($s.Kind -eq 'capture') {
        $shots = @(Get-ChildItem -LiteralPath $s.Dir -Filter 'shot*.png' -File -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { Read-PngInfo $_.FullName })
    }
    $exitOk = ($r.Killed -or ($null -ne $r.Code -and $r.Code -eq 0))
    $valid = ($exitOk -and -not $r.TimedOut -and $null -ne $render -and $render.IntervalsUsed -ge 2)
    if ($r.TimedOut) { Add-Failure 'Run' $s.Name 'timeout' "no exit within $(Num $timeout) s; stopped by pid" }
    elseif (-not $exitOk) { Add-Failure 'Run' $s.Name 'exit' "exit code $($r.Code), see $($r.ErrLog)" }
    if ($s.Kind -eq 'timing' -or $s.Kind -eq 'alloc') {
        if ($null -eq $render) { $notes.Add('no loop-log lines parsed'); Add-Unavailable 'Run' $s.Name 'frame metrics' 'no HORIZON_LOG_LOOPS lines in the log' }
        elseif ($render.IntervalsUsed -lt 2) { $notes.Add("only $($render.IntervalsUsed) Render interval(s) after warm-up"); Add-Unavailable 'Run' $s.Name 'frame metrics' "only $($render.IntervalsUsed) measured Render interval(s)" }
    }
    if ($s.Kind -eq 'alloc') {
        if (-not $render -or $null -eq $render.MedianBytesPerTurn) { Add-Unavailable 'Allocation' $s.Name 'bytes per turn' 'the loop line carried no bytes-a-turn figure' }
    }
    if ($RustBackend -ne 'inherit' -and $isRustSide) {
        if (-not $actualBackend) { Add-Failure 'Backend' $s.Name 'adapter-missing' "requested RustBackend=$RustBackend but no HORIZON_GPU_DEVICE line was printed" }
        elseif ($RustBackend -ne 'default' -and $actualBackend.ToLowerInvariant() -ne $RustBackend.ToLowerInvariant()) {
            Add-Failure 'Backend' $s.Name 'adapter-mismatch' "requested RustBackend=$RustBackend but announced backend=$actualBackend ($adapterLine)"
        }
    }
    if ($s.Kind -eq 'capture') {
        if ($shots.Count -eq 0) { Add-Failure 'Capture' $s.Name 'capture-missing' 'no shot*.png was written' }
        elseif ($shots.Count -lt $ShotCount) { Add-Failure 'Capture' $s.Name 'capture-short' "$($shots.Count) of $ShotCount pictures written" }
    }
    if ($GpuMemory -and $null -eq $r.GpuPeakMB) { $notes.Add('-GpuMemory: the OS counter gave no value for this pid') }
    if ($s.Pair.Group -eq 'gallery') { $notes.Add($(if ($isRustSide) { "window $Resolution is the requested size, not read back" } else { 'window fixed at 1600x900 by Horizon.Testing, not read back' })) }
    else { $notes.Add("window $($s.Pair.Window) is the sample's own size, not read back") }
    $res = [pscustomobject][ordered]@{
        runId = $runId; run = $s.Name; pair = $s.Pair.Id; group = $s.Pair.Group; side = $s.Side; kind = $s.Kind; repetition = $s.Rep
        comparable = $s.Pair.Comparable; comparableNote = $s.Pair.Notes; mode = $s.Pair.Mode; matched = $matched
        buildMode = $(if (($s.Pair.Group -eq 'gallery') -and (($s.Side -eq 'Rust' -and $RustExe) -or ($s.Side -eq 'RustBaseline') -or ($s.Side -eq 'CSharp' -and $CSharpExe))) { 'prebuilt (not verified)' } else { 'release' })
        window = $(if ($s.Pair.Group -eq 'gallery' -and $isRustSide) { $Resolution } else { $s.Pair.Window })
        command = "$exe $($s.ArgString)"; workingDirectory = $s.WorkDir
        env = (($s.Env.GetEnumerator() | Where-Object { $_.Value } | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ')
        boundedBy = $s.BoundedBy; requestedDurationSec = $DurationSec; loopLogIntervalSec = $LogLoopsSec; warmupIntervalsDropped = $WarmupIntervals
        wallSec = [math]::Round($r.WallSec, 3); wallMinusRequestedSec = [math]::Round($r.WallSec - $DurationSec, 3)
        exitCode = $r.Code; timedOut = $r.TimedOut; killedAtDuration = $r.Killed; valid = $valid
        renderIntervalsUsed = $(if ($render) { $render.IntervalsUsed } else { $null })
        renderRatePerSecMedian = $(if ($render) { $render.MedianRatePerSec } else { $null })
        renderMsPerTurnMedian = $(if ($render) { $render.MedianMsPerTurn } else { $null })
        renderWorstTurnMs = $(if ($render) { $render.WorstTurnMs } else { $null })
        renderBytesPerTurnMedian = $(if ($render -and $s.Kind -eq 'alloc') { $render.MedianBytesPerTurn } else { $null })
        loops = $loops
        gpuFrameMsMedian = $(if ($gpuMs.Count -gt 0) { Get-Median $gpuMs } else { $null })
        deviceMemInUseMBPeak = Get-Peak $devUsed
        engineWorkingSetMBPeak = Get-Peak $selfWs
        osWorkingSetMBPeak = Get-Peak @($r.Samples | ForEach-Object { $_.PeakWs / 1MB })
        osPrivateMBPeak = Get-Peak @($r.Samples | ForEach-Object { $_.Priv / 1MB })
        osCpuSecLastSample = $(if ($r.Samples.Count -gt 0) { [math]::Round(($r.Samples | Select-Object -Last 1).Cpu, 2) } else { $null })
        osSamples = $r.Samples.Count
        gpuDedicatedMBPeakOs = $r.GpuPeakMB
        rustGpuPathLine = $rustGpuPath
        requestedBackend = $(if ($s.Side -ne 'CSharp') { $RustBackend } else { 'csharp-default' })
        actualBackend = $actualBackend
        adapterName = $adapterName
        adapterLine = $adapterLine
        rustGpuQueueMsMedian = $(if ($gpuDiag) { $gpuDiag.QueueMsMedian } else { $null })
        rustGpuQueueMsMax = $(if ($gpuDiag) { $gpuDiag.QueueMsMax } else { $null })
        rustGpuAllocatorBytesMax = $(if ($gpuDiag) { $gpuDiag.AllocatorBytesMax } else { $null })
        gpuDiagnostics = $gpuDiag
        captureRequestedAtSec = $(if ($s.Kind -eq 'capture') { $CaptureAtSec } else { $null })
        captureCountRequested = $(if ($s.Kind -eq 'capture') { $ShotCount } else { $null })
        captures = $shots
        stdoutLog = $r.OutLog; stderrLog = $r.ErrLog
        notes = @($notes)
    }
    $results.Add($res)
    Write-Host ("[done] {0}: exit {1}, wall {2:N2}s, Render {3}/s {4} ms{5}" -f $s.Name, $r.Code, $r.WallSec,
        $(if ($render) { $render.MedianRatePerSec } else { 'n/a' }), $(if ($render) { $render.MedianMsPerTurn } else { 'n/a' }),
        $(if ($r.TimedOut) { ' TIMED OUT' } else { '' }))
}

$resizeResults = New-Object System.Collections.Generic.List[object]
function Invoke-ResizeSpec($s) {
    if (-not (Test-Path -LiteralPath $s.Exe)) { Add-Failure 'Resize' $s.Name 'exe-missing' "$($s.Exe) does not exist (use -Build or give -RustExe/-CSharpExe)"; return }
    if (-not (Initialize-WindowDriver)) { Add-Failure 'Resize' $s.Name 'driver-unavailable' $script:WinDriverError; return }
    New-Item -ItemType Directory -Force -Path $s.Dir | Out-Null
    $cfg = @{ Sizes = $resizeSizes; IdleSec = $ResizeIdleSec; SettleSec = $ResizeSettleSec; ConfirmSec = $ResizeConfirmSec; FinalIdleSec = $ResizeFinalIdleSec
        WaitWindowSec = $ResizeWindowWaitSec; CloseGraceSec = $ResizeCloseGraceSec
        LogPaths = @((Join-Path $s.Dir 'stdout.log'), (Join-Path $s.Dir 'stderr.log')) }
    $st = New-ResizeState $cfg
    $timeout = $ResizeWindowWaitSec + $ResizeIdleSec + $resizeSizes.Count * ($ResizeConfirmSec + $ResizeSettleSec) + $ResizeFinalIdleSec + $ResizeCloseGraceSec + $TimeoutPaddingSec
    Write-Host "[run ] $($s.Name)  (window driver: this run's own window only)"
    $r = Invoke-Owned -Exe $s.Exe -ArgString $s.ArgString -WorkDir $s.WorkDir -EnvMap $s.Env -OutDir $s.Dir -TimeoutSec $timeout `
        -Sample $SampleSec -Gpu ([bool]$GpuMemory) -OnPoll ${function:Step-ResizeDriver} -PollState $st -PollMs 100
    Read-ResizeLog $st $r.WatchSec
    $ev = Get-ResizeEvidence $st $LogLoopsSec $WarmupIntervals
    $shots = @(); $capEv = @()
    if ($s.Kind -eq 'resizeshot') {
        $shots = @(Get-ChildItem -LiteralPath $s.Dir -Filter 'shot*.png' -File -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { Read-PngInfo $_.FullName })
        $capEv = @(Get-ResizeCaptureEvidence $st $shots)
        if ($shots.Count -eq 0) { Add-Failure 'Resize' $s.Name 'capture-missing' 'no shot*.png was written' }
        foreach ($row in $capEv) { if (-not $row.picture) { Add-Unavailable 'Resize' $s.Name "picture for step $($row.step)" $row.note } }
    }
    $stop = [string]$st.StopReason
    $lastEvent = $(if ($st.Events.Count -gt 0) { $st.Events[$st.Events.Count - 1].detail } else { '' })
    if ($r.TimedOut) { Add-Failure 'Resize' $s.Name 'timeout' "no exit within $(Num $timeout) s; stopped by pid" }
    elseif ($stop) { Add-Failure 'Resize' $s.Name $stop "$lastEvent" }
    elseif ($null -eq $st.CloseSentT) { Add-Failure 'Resize' $s.Name 'exited-early' "the program left in phase '$($st.Phase)' before the close request; see $($r.ErrLog)" }
    elseif ($null -eq $r.Code -or $r.Code -ne 0) { Add-Failure 'Resize' $s.Name 'exit' "exit code $($r.Code) after the close request, see $($r.ErrLog)" }
    foreach ($step in $ev.steps) { if (-not $step.confirmed) { Add-Failure 'Resize' $s.Name 'resize-unconfirmed' "step $($step.step): asked for $($step.requested), the window reported $($step.clientAfter) after $(Num $ResizeConfirmSec) s" } }
    if ($ev.renderLinesTotal -eq 0) { Add-Unavailable 'Resize' $s.Name 'Render loop lines' 'no loop-log line was seen, so idle and recovery cannot be read from the log (an idle event-driven program may log nothing)' }
    $idleMeaning = $(if ($s.Pair.Mode -eq 'application') { 'event driven: Render turns while nothing asks for a frame are idle redraw demand' } else { 'game mode renders continuously: the idle phases are not idle' })
    $resizeText = (Read-LogText $r.OutLog) + "`n" + (Read-LogText $r.ErrLog)
    $rustAdapterMatch = [regex]::Match($resizeText, 'HORIZON_GPU_DEVICE\s+name="(?<name>[^"]*)"\s+backend=(?<backend>\S+)\s+type=(?<type>\S+)')
    $csGfxMatch = [regex]::Match($resizeText, '\[Graphics\]\s+(?<backend>Vulkan\s+[\d.]+|DirectX\s+[\d.]+|D3D\d+\s*[\d.]*|OpenGL\s+[\d.]+)\s+on\s+(?<name>[^\r\n(]+)(?:\s*\((?<driver>[^)]*)\))?')
    $resizeAdapterLine = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Value } else { '' }
    $resizeAdapterName = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Groups['name'].Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Groups['name'].Value.Trim() } else { $null }
    $resizeActualBackend = if ($rustAdapterMatch.Success) { $rustAdapterMatch.Groups['backend'].Value } elseif ($csGfxMatch.Success) { $csGfxMatch.Groups['backend'].Value } else { $null }
    $resizeResults.Add([pscustomobject][ordered]@{
        runId = $runId; run = $s.Name; pair = $s.Pair.Id; group = $s.Pair.Group; side = $s.Side; kind = $s.Kind; mode = $s.Pair.Mode; comparable = $s.Pair.Comparable
        requestedBackend = $(if ($s.Side -ne 'CSharp') { $RustBackend } else { 'csharp-default' })
        actualBackend = $resizeActualBackend; adapterName = $resizeAdapterName; adapterLine = $resizeAdapterLine
        command = "$($s.Exe) $($s.ArgString)"; workingDirectory = $s.WorkDir
        env = (($s.Env.GetEnumerator() | Where-Object { $_.Value } | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ')
        boundedBy = 'window-close'; plan = [ordered]@{ sizes = @($resizeSizes | ForEach-Object { "$($_[0])x$($_[1])" }); idleSec = $ResizeIdleSec; confirmSec = $ResizeConfirmSec; settleSec = $ResizeSettleSec; finalIdleSec = $ResizeFinalIdleSec; closeGraceSec = $ResizeCloseGraceSec }
        exitCode = $r.Code; timedOut = $r.TimedOut; stoppedByRunner = $r.StoppedByHook; wallSec = [math]::Round($r.WallSec, 2)
        idleMeaning = $idleMeaning
        scope = 'windowConfirmSec is the time for the window system to report the requested client size after an asynchronous SetWindowPos, polled about every 100 ms. It is window feedback: it says nothing about when a frame was drawn and is not frame latency. Render figures come from the program loop log, stamped on arrival at the runner (about 0.1 s granularity plus the program buffering); an interval that could touch a neighbouring phase is left out.'
        evidence = $ev; captureEvidence = $capEv; captures = $shots; events = @($st.Events)
        osWorkingSetMBPeak = Get-Peak @($r.Samples | ForEach-Object { $_.PeakWs / 1MB }); stdoutLog = $r.OutLog; stderrLog = $r.ErrLog
        notes = @($r.Notes) })
    Write-Host ("[done] {0}: exit {1}, window {2}, {3} step(s), {4} Render line(s)" -f $s.Name, $r.Code, $(if ($ev.windowFound) { 'found' } else { 'NOT found' }), @($ev.steps).Count, $ev.renderLinesTotal)
}

$discovery = $null
function Get-TestBinaryFreshness {
    # How old the test binary is against the sources it was built from. A reused binary can be behind the tree.
    $dll = Join-Path $testArtifactsUsed 'bin\Horizon.Tests\release\Horizon.Tests.dll'
    if (-not (Test-Path -LiteralPath $dll)) { return [pscustomobject][ordered]@{ binary = $dll; exists = $false } }
    $bt = (Get-Item -LiteralPath $dll).LastWriteTime
    $dirs = @(Get-ChildItem -LiteralPath $CSharpRoot -Directory | Where-Object { $_.Name -match '^(Horizon|AutoVoxel)' } | ForEach-Object { $_.FullName })
    $newer = New-Object System.Collections.Generic.List[string]
    $count = 0
    foreach ($d in $dirs) {
        foreach ($f in (Get-ChildItem -LiteralPath $d -Recurse -File -Include *.cs, *.csproj, *.slang -ErrorAction SilentlyContinue)) {
            if ($f.FullName -match '\\(obj|bin)\\') { continue }
            if ($f.LastWriteTime -gt $bt) { $count++; if ($newer.Count -lt 8) { $newer.Add($f.FullName.Substring($CSharpRoot.Length).TrimStart('\') + ' ' + $f.LastWriteTime.ToString('yyyy-MM-dd HH:mm')) } }
        }
    }
    return [pscustomobject][ordered]@{ binary = $dll; exists = $true; builtAt = $bt.ToString('yyyy-MM-dd HH:mm:ss'); sourcesNewerThanBinary = $count; firstNewer = $newer.ToArray(); reused = [bool]$TestArtifactsPath }
}

$discovery = $null
function Invoke-Discovery {
    Write-Host '[run ] csharp test discovery (dotnet test --list-tests, whole project and with the filter; no test is executed)'
    $script:testBinary = Get-TestBinaryFreshness
    if ($script:testBinary.exists -and $script:testBinary.sourcesNewerThanBinary -gt 0) {
        Write-Host ("[warn] {0} source file(s) are newer than the test binary built {1}; the tests run against that older build" -f $script:testBinary.sourcesNewerThanBinary, $script:testBinary.builtAt)
    }
    $da = Invoke-Owned -Exe $dotnet -ArgString ($discoverAllArgs -join ' ') -WorkDir $CSharpRoot -EnvMap $dotnetEnv -OutDir (Join-Path $runDir 'tests-discover-all') -TimeoutSec $TestTimeoutSec -Sample $SampleSec
    $allNames = @(Read-TestList ((Read-LogText $da.OutLog) + "`n" + (Read-LogText $da.ErrLog)))
    $allFile = Join-Path $runDir 'tests-all.txt'
    [System.IO.File]::WriteAllText($allFile, ($allNames -join "`r`n") + "`r`n", $utf8)
    $d = Invoke-Owned -Exe $dotnet -ArgString ($discoverArgs -join ' ') -WorkDir $CSharpRoot -EnvMap $dotnetEnv -OutDir (Join-Path $runDir 'tests-discover') -TimeoutSec $TestTimeoutSec -Sample $SampleSec
    $text = (Read-LogText $d.OutLog) + "`n" + (Read-LogText $d.ErrLog)
    $names = @(Read-TestList $text)
    $gate = Test-TestDiscovery $names $testIncluded ([string]$matrix.TestNames3D) ([bool]$TestFilter) $allNames $testReviewed
    $listFile = Join-Path $runDir 'tests-discovered.txt'
    [System.IO.File]::WriteAllText($listFile, ($names -join "`r`n") + "`r`n", $utf8)
    if ($da.TimedOut) { Add-Failure 'Discover' 'csharp-tests' 'timeout' "the whole-project listing did not end within $TestTimeoutSec s" }
    elseif ($da.Code -ne 0) { Add-Failure 'Discover' 'csharp-tests' 'exit' "dotnet test --list-tests (whole project) exit code $($da.Code), see $($da.OutLog)" }
    if ($d.TimedOut) { Add-Failure 'Discover' 'csharp-tests' 'timeout' "no exit within $TestTimeoutSec s" }
    elseif ($d.Code -ne 0) { Add-Failure 'Discover' 'csharp-tests' 'exit' "dotnet test --list-tests exit code $($d.Code), see $($d.OutLog)" }
    foreach ($pr in @($gate.Problems)) { Add-Failure 'Discover' 'csharp-tests' $pr.Kind $pr.Detail }
    $ok = ((-not $d.TimedOut) -and ($d.Code -eq 0) -and (-not $da.TimedOut) -and ($da.Code -eq 0) -and $gate.Ok)
    Write-Host ("[done] discovery: exit {0}, {1} of {2} test(s) selected, {3} class(es), {4} problem(s)" -f $d.Code, $gate.Total, $allNames.Count, @($gate.ByClass).Count, @($gate.Problems).Count)
    return [pscustomobject][ordered]@{ command = "dotnet $($discoverArgs -join ' ')"; allCommand = "dotnet $($discoverAllArgs -join ' ')"; filter = $testFilterText; customFilter = [bool]$TestFilter
        exitCode = $d.Code; timedOut = $d.TimedOut; wallSec = [math]::Round($d.WallSec, 1); total = $gate.Total; allTests = $allNames.Count; byClass = $gate.ByClass; review = $gate.Review
        problems = $gate.Problems; ok = $ok; listFile = $listFile; allListFile = $allFile; stdoutLog = $d.OutLog; binary = $script:testBinary }
}

function Invoke-CheckSpec($c) {
    if (-not (Test-Path -LiteralPath $c.Exe)) { Add-Failure 'Checks' $c.Name 'exe-missing' "$($c.Exe) does not exist"; return }
    New-Item -ItemType Directory -Force -Path $c.Dir | Out-Null
    Write-Host "[run ] $($c.Name)"
    $r = Invoke-Owned -Exe $c.Exe -ArgString $c.ArgString -WorkDir $c.Work -EnvMap $c.Env -OutDir $c.Dir -TimeoutSec $c.Timeout -Sample $SampleSec
    $text = (Read-LogText $r.OutLog) + "`n" + (Read-LogText $r.ErrLog)
    $isAlloc = [bool]$c.PSObject.Properties['AllocationCheck']
    $expected = @($(if ($c.PSObject.Properties['ExpectedIds']) { $c.ExpectedIds } else { @() }))
    $reportFile = $c.Json; $summaryLine = $null
    $doc = Read-CheckJson $c.Json
    if ($c.Side -eq 'CSharp') {
        # The harness writes the original CheckReport to report.json. What the program printed is parsed too, and the two must agree.
        $log = Read-CSharpCheckLog $text
        if ($log.Summary) { $summaryLine = $log.Summary.Line }
        if ($null -eq $doc) {
            $rows = @($log.Rows); $source = 'stdout text (report.json missing)'
            $problems = @([pscustomobject]@{ Kind = 'report-missing'; Detail = "no readable report at $($c.Json)" }) + @(Test-CheckReport 'CSharp' $rows $log.Summary $r.Code $expected $null)
        } else {
            $rows = @($doc.Rows); $source = 'report.json (original CheckReport) and stdout lines'
            $problems = @(Test-CheckReport 'CSharp' $rows $log.Summary $r.Code $expected $doc) + @(Compare-CheckRows $log.Rows $rows 'the printed lines' 'report.json')
        }
    } else {
        $source = 'report.json'
        if ($null -eq $doc) { $rows = @(); $problems = @([pscustomobject]@{ Kind = 'report-missing'; Detail = "no readable report at $($c.Json)" }) }
        else { $rows = @($doc.Rows); $problems = @(Test-CheckReport 'Rust' $rows $null $r.Code $expected $doc) }
    }
    foreach ($pr in $problems) { Add-Failure 'Checks' $c.Name $pr.Kind $pr.Detail }
    if ($r.TimedOut) { Add-Failure 'Checks' $c.Name 'timeout' "no exit within $($c.Timeout) s" }
    elseif ($null -eq $r.Code) { Add-Failure 'Checks' $c.Name 'exit' 'exit code unreadable' }
    elseif ($r.Code -ne 0 -and @($rows | Where-Object { $_.Failed -gt 0 }).Count -eq 0) { Add-Failure 'Checks' $c.Name 'exit' "exit code $($r.Code) with no failed check reported, see $($r.ErrLog)" }
    foreach ($row in $rows) {
        if ($row.Failed -gt 0) { Add-Failure 'Checks' "$($c.Name)/$($row.Id)" 'check-failed' "$($row.Failed) of $($row.Count) did not hold: $((@($row.Failures) | Select-Object -First 3) -join ' | ')" }
        if ($row.Skipped -gt 0) { Add-Unavailable 'Checks' "$($c.Name)/$($row.Id)" "$($row.Skipped) skipped check(s)" ((@($row.Skips) | Select-Object -First 3) -join ' | ') }
        if ($row.Note -and $row.Note -match 'unsupported|never finished') {
            if ($row.Note -match 'never finished') { Add-Failure 'Checks' "$($c.Name)/$($row.Id)" 'check-hung' $row.Note } else { Add-Unavailable 'Checks' "$($c.Name)/$($row.Id)" 'check scene' $row.Note }
        }
    }
    if ($isAlloc) {
        $needsFeature = @($rows | Where-Object { @($_.Skips) -match 'allocation-counts' }).Count
        if ($needsFeature -gt 0) { Add-Unavailable 'Allocation' $c.Name 'allocation counters' 'the build did not enable allocation-counts; the check skipped and proves nothing' }
        elseif ($rows.Count -eq 0) { Add-Unavailable 'Allocation' $c.Name 'allocation counters' 'no check row was reported' }
    }
    $checkResults.Add([pscustomobject][ordered]@{
        run = $c.Name; side = $c.Side; command = "$($c.Exe) $($c.ArgString)"; exitCode = $r.Code; timedOut = $r.TimedOut; wallSec = [math]::Round($r.WallSec, 1)
        source = $source; reportFile = $reportFile; summaryLine = $summaryLine; allocationCheck = $isAlloc
        count = [int](($rows | Measure-Object Count -Sum).Sum); failed = [int](($rows | Measure-Object Failed -Sum).Sum)
        skipped = [int](($rows | Measure-Object Skipped -Sum).Sum); scenes = $rows
        reportProblems = $problems; stdoutLog = $r.OutLog; stderrLog = $r.ErrLog })
    Write-Host ("[done] {0}: exit {1}, {2} scene(s), {3} failed, {4} skipped, {5} report problem(s)" -f $c.Name, $r.Code, $rows.Count, (($rows | Measure-Object Failed -Sum).Sum), (($rows | Measure-Object Skipped -Sum).Sum), $problems.Count)
}

if (-not $buildOk) {
    Write-Host 'compare-2d: a build failed; no runs were started.'
} else {
    $headedCount = $specs.Count + $checkSpecs.Count
    $headed = $headedCount -gt 0
    $desktopOk = $true
    if ($headed) {
        Write-Host "[wait] shared desktop mutex $($script:LiveDesktopMutexName) (up to $LiveDesktopWaitSec s)"
        $ld = Enter-LiveDesktop $LiveDesktopWaitSec
        if ($ld.Acquired) {
            Write-Host "[lock] shared desktop mutex held$(if ($ld.Abandoned) { ' (it was abandoned by a dead owner; taken over)' })"
        } else {
            $desktopOk = $false
            Add-Failure 'Runs' 'live-desktop' 'live-desktop' "another process held $($script:LiveDesktopMutexName) for $LiveDesktopWaitSec s; no headed run was started (contention, not a test result)"
        }
    }
    try {
    if ($desktopOk) {
    foreach ($s in $specs) { Invoke-Spec $s }
    if ($csChecksRun -and $csChecksNotRun.Count -gt 0) {
        Add-Unavailable 'Checks' 'checks-csharp' "$($csChecksNotRun.Count) C# check scene(s) not run" ($csChecksNotRun -join ', ')
    }
    foreach ($c in $checkSpecs) { Invoke-CheckSpec $c }
    }
    } finally { if ($headed) { Exit-LiveDesktop } }
    if ($stages.Contains('Discover') -or $stages.Contains('Tests')) { $discovery = Invoke-Discovery }
    if ($stages.Contains('Tests') -and -not ($discovery -and $discovery.ok)) {
        Add-Failure 'Tests' 'csharp-tests' 'not-run' 'the discovery gate found problems (or could not list the tests), so no test was executed; see the Discover failures'
    }
    if ($stages.Contains('Tests') -and $discovery -and $discovery.ok) {
        Write-Host '[run ] csharp tests (dotnet test with the reviewed 2D/UI filter)'
        $watch = New-ChildWatch
        $t = Invoke-Owned -Exe $dotnet -ArgString ($testArgs -join ' ') -WorkDir $CSharpRoot -EnvMap $dotnetEnv -OutDir (Join-Path $runDir 'tests-run') -TimeoutSec $TestTimeoutSec -Sample $SampleSec `
            -OnPoll ${function:Step-ChildWatch} -PollState $watch -PollMs 300
        $okNames = @($matrix.TestHostProcessNames | ForEach-Object { $_.ToLowerInvariant() })
        $helperNames = @{}
        if ($matrix.TestHelperProcesses) { foreach ($k in $matrix.TestHelperProcesses.Keys) { $helperNames[([string]$k).ToLowerInvariant()] = [string]$matrix.TestHelperProcesses[$k] } }
        $children = @($watch.Seen.Keys | Sort-Object | ForEach-Object {
            $nm = $_.ToLowerInvariant()
            $host_ = ($okNames -contains $nm -or $nm.StartsWith('testhost'))
            [pscustomobject][ordered]@{ name = $_; firstSeenSec = $watch.Seen[$_]; expected = $host_; helper = $helperNames.ContainsKey($nm); helperReason = $(if ($helperNames.ContainsKey($nm)) { $helperNames[$nm] } else { $null })
                distinctPids = $(if ($watch.Pids.ContainsKey($_)) { $watch.Pids[$_].Count } else { 0 }); commandLines = @($(if ($watch.Cmd.ContainsKey($_)) { $watch.Cmd[$_] } else { @() })) } })
        foreach ($c in @($children | Where-Object { -not $_.expected -and -not $_.helper })) { Add-Failure 'Tests' 'csharp-tests' 'child-process' "the test run had a child process $($c.name), first seen at $($c.firstSeenSec) s; a test started a program that is not a listed local helper" }
        $trx = Read-Trx (Join-Path $runDir 'tests\tests-2d.trx')
        if ($t.TimedOut) { Add-Failure 'Tests' 'csharp-tests' 'timeout' "no exit within $TestTimeoutSec s" }
        elseif ($null -eq $trx) { Add-Failure 'Tests' 'csharp-tests' 'report-missing' "no readable tests-2d.trx (exit $($t.Code)); see $($t.OutLog)" }
        else {
            if ($trx.Failed -gt 0) { foreach ($f in $trx.FailedTests) { Add-Failure 'Tests' $f.Test 'test-failed' $f.Message } }
            if ($trx.Executed -eq 0) { Add-Failure 'Tests' 'csharp-tests' 'nothing-ran' 'the filter selected no test' }
            if ($trx.NotExecuted -gt 0) { Add-Unavailable 'Tests' 'csharp-tests' "$($trx.NotExecuted) test(s) not executed" 'skipped or not run by the runner' }
        }
        $failedByClass = @()
        if ($trx) { $failedByClass = @($trx.FailedTests | Group-Object { Get-TestClassName $_.Test } | Sort-Object Count -Descending | ForEach-Object { [pscustomobject][ordered]@{ class = $_.Name; failed = $_.Count } }) }
        $testResult = [pscustomobject][ordered]@{ command = "dotnet $($testArgs -join ' ')"; filter = $testFilterText; exitCode = $t.Code; timedOut = $t.TimedOut
            wallSec = [math]::Round($t.WallSec, 1); trx = $trx; failedByClass = $failedByClass; binary = $testBinary; childProcesses = $children; childPolls = $watch.Polls
            outputRoot = $OutputRoot; trxFile = (Join-Path $runDir 'tests\tests-2d.trx'); stdoutLog = $t.OutLog; stderrLog = $t.ErrLog }
        Write-Host ("[done] csharp tests: exit {0}{1}" -f $t.Code, $(if ($trx) { ", $($trx.Passed) passed, $($trx.Failed) failed, $($trx.NotExecuted) not executed of $($trx.Total)" } else { '' }))
    }
}

# ---- image comparison of paired captures ---------------------------------------------------------------------
$imageResults = New-Object System.Collections.Generic.List[object]
if ($buildOk -and $stages.Contains('Capture') -and -not $NoImageDiff -and ($sides -contains 'CSharp') -and ($sides -contains 'Rust')) {
    foreach ($pairId in @($results | Where-Object { $_.kind -eq 'capture' } | ForEach-Object { $_.pair } | Select-Object -Unique)) {
        $cs = @($results | Where-Object { $_.kind -eq 'capture' -and $_.pair -eq $pairId -and $_.side -eq 'CSharp' } | Select-Object -First 1)
        $rs = @($results | Where-Object { $_.kind -eq 'capture' -and $_.pair -eq $pairId -and $_.side -eq 'Rust' } | Select-Object -First 1)
        if ($cs.Count -ne 1 -or $rs.Count -ne 1) { continue }
        $pa = @($cs[0].captures | Where-Object { $_.Exists }); $pb = @($rs[0].captures | Where-Object { $_.Exists })
        if ($pa.Count -eq 0 -or $pb.Count -eq 0) { Add-Unavailable 'Images' $pairId 'image comparison' "a side wrote no picture (C# $($pa.Count), Rust $($pb.Count))"; continue }
        if ($pa.Count -ne $pb.Count) { Add-Unavailable 'Images' $pairId 'some pictures' "unequal numbers of pictures (C# $($pa.Count), Rust $($pb.Count)); the first $([math]::Min($pa.Count, $pb.Count)) are paired in file-name order" }
        for ($i = 0; $i -lt [math]::Min($pa.Count, $pb.Count); $i++) {
            $label = '{0}-shot{1}' -f $pairId, ($i + 1)
            $cmp = Compare-ImagePair $pa[$i].Path $pb[$i].Path (Join-Path $runDir "images\$pairId") $label $diffTilesX $diffTilesY $diffIgnore $DiffAmplify
            $cmp | Add-Member -NotePropertyName pair -NotePropertyValue $pairId
            $cmp | Add-Member -NotePropertyName pairComparable -NotePropertyValue ([string]($pairs | Where-Object { $_.Id -eq $pairId } | Select-Object -First 1).Comparable)
            $cmp | Add-Member -NotePropertyName order -NotePropertyValue 'C# is image A (left), Rust is image B (middle), the amplified difference is on the right'
            $imageResults.Add($cmp)
            if (-not $cmp.compared) { Add-Unavailable 'Images' $label 'pixel comparison' $cmp.reason }
        }
    }
}

# ---- summary -------------------------------------------------------------------------------------------------
$summary = New-Object System.Collections.Generic.List[string]
function Say([string]$Line) { $summary.Add($Line); Write-Host $Line }
function Fmt($v) { if ($null -eq $v) { return 'n/a' } return [string]$v }

Say ''
Say "== compare-2d summary $runId =="
Say "host: $($hardware['cpu']); $(($hardware['gpus'] | ForEach-Object { "$($_['name']) $($_['driver'])" }) -join ', '); tools: $(($toolInfo.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' | ')"
Say "conditions: $(Num $DurationSec) s, warm-up $WarmupIntervals interval(s) dropped, vsync off, audio $(if ($AudioOn) { 'on' } else { 'off' }), bound $Bound, matched=$matched. Frame figures are loop CPU work from the engines' own logs, not presented-frame or GPU time."

$timing = @($results | Where-Object { $_.kind -eq 'timing' })
$spreads = @{}
if ($timing.Count -gt 0) {
    Say ''
    Say 'timing (valid runs only; Render loop; min..max across repetitions)'
    foreach ($g in ($timing | Group-Object pair, side)) {
        $x = @($g.Group)
        $okRuns = @($x | Where-Object { $_.valid })
        $ms = Get-Spread @($okRuns | ForEach-Object { $_.renderMsPerTurnMedian })
        $rate = Get-Spread @($okRuns | ForEach-Object { $_.renderRatePerSecMedian })
        $wall = Get-Spread @($x | ForEach-Object { $_.wallSec })
        $spreads["$($x[0].pair)|$($x[0].side)"] = $ms
        Say ("{0,-18} {1,-13} {2,-11} mode {3,-11} valid {4}/{5}  ms/turn {6} [{7}..{8}]  turns/s {9}  wall {10} s  worst {11} ms" -f $x[0].pair, $x[0].side, $x[0].comparable, $x[0].mode,
            $okRuns.Count, $x.Count, (Fmt $ms.Median), (Fmt $ms.Min), (Fmt $ms.Max), (Fmt $rate.Median), (Fmt $wall.Median), (Fmt (Get-Peak @($okRuns | ForEach-Object { $_.renderWorstTurnMs }))))
    }
    Say ''
    Say "paired comparisons (Render ms per turn; ratio = left / right; needs $MinValidRuns valid runs each and a pair that is not incomparable)"
    foreach ($pid2 in ($timing | ForEach-Object { $_.pair } | Select-Object -Unique)) {
        $any = $timing | Where-Object { $_.pair -eq $pid2 } | Select-Object -First 1
        $legs = @()
        if ($allSides -contains 'Rust' -and $allSides -contains 'CSharp') { $legs += , @('Rust', 'CSharp') }
        if ($allSides -contains 'Rust' -and $allSides -contains 'RustBaseline') { $legs += , @('Rust', 'RustBaseline') }
        foreach ($leg in $legs) {
            $a = $spreads["$pid2|$($leg[0])"]; $b = $spreads["$pid2|$($leg[1])"]
            if ($any.comparable -eq 'incomparable' -and $leg[1] -eq 'CSharp') { $verdict = "n/a (incomparable: $($any.comparableNote))"; $ratio = $null }
            elseif ($null -eq $a -or $null -eq $b) { $verdict = 'n/a (a side produced no valid run)'; $ratio = $null }
            else { $cmp = Compare-Spreads $a $b $RegressionPct $MinValidRuns; $verdict = $cmp.Verdict; $ratio = $cmp.Ratio }
            if ($leg[1] -eq 'CSharp') { $verdict += '; loops and work are not proven equal, read the captures' }
            Say ("{0,-18} {1} / {2}: ratio {3}  {4}" -f $pid2, $leg[0], $leg[1], (Fmt $ratio), $verdict)
        }
    }
}

if ($Baseline) {
    Say ''
    Say "against stored baseline $Baseline (Rust, Render ms per turn)"
    try {
        $old = [System.IO.File]::ReadAllText($Baseline, $utf8) | ConvertFrom-Json
        $oldCpu = [string]$old.hardware.cpu
        $differs = @()
        if ($oldCpu -ne [string]$hardware['cpu']) { $differs += 'cpu' }
        if ([double]$old.options.durationSec -ne $DurationSec) { $differs += 'durationSec' }
        if ([double]$old.options.logLoopsSec -ne $LogLoopsSec) { $differs += 'logLoopsSec' }
        if ([int]$old.options.warmupIntervals -ne $WarmupIntervals) { $differs += 'warmupIntervals' }
        foreach ($pid2 in ($timing | ForEach-Object { $_.pair } | Select-Object -Unique)) {
            $cur = $spreads["$pid2|Rust"]
            $oldRuns = @($old.runs | Where-Object { $_.kind -eq 'timing' -and $_.side -eq 'Rust' -and $_.pair -eq $pid2 -and $_.valid -and $_.buildMode -eq 'release' })
            if ($differs.Count -gt 0) { Say ("{0,-18} n/a (baseline differs in: {1})" -f $pid2, ($differs -join ', ')); continue }
            if ($null -eq $cur -or $oldRuns.Count -eq 0) { Say ("{0,-18} n/a (no valid Rust runs on one side)" -f $pid2); continue }
            $cmp = Compare-Spreads $cur (Get-Spread @($oldRuns | ForEach-Object { $_.renderMsPerTurnMedian })) $RegressionPct $MinValidRuns
            Say ("{0,-18} ratio {1}  {2}" -f $pid2, (Fmt $cmp.Ratio), $cmp.Verdict)
        }
    } catch { Say "n/a (baseline could not be read: $($_.Exception.Message))" }
}

$caps = @($results | Where-Object { $_.kind -eq 'capture' })
if ($caps.Count -gt 0) {
    Say ''
    Say 'captures (existence, size and hash; the pixel comparison of paired pictures follows)'
    foreach ($c in $caps) {
        $first = @($c.captures) | Select-Object -First 1
        Say ("{0,-34} {1} file(s) of {2}  {3}x{4}  sha256 {5}  backend={6}  adapter={7}" -f $c.run, @($c.captures).Count, $c.captureCountRequested, (Fmt $first.Width), (Fmt $first.Height), (Fmt $first.Sha256), (Fmt $c.actualBackend), (Fmt $c.adapterName))
    }
    foreach ($pid2 in ($caps | ForEach-Object { $_.pair } | Select-Object -Unique)) {
        $cs = @($caps | Where-Object { $_.pair -eq $pid2 -and $_.side -eq 'CSharp' } | Select-Object -First 1)
        $rs = @($caps | Where-Object { $_.pair -eq $pid2 -and $_.side -eq 'Rust' } | Select-Object -First 1)
        if ($cs.Count -eq 1 -and $rs.Count -eq 1) {
            $c1 = @($cs[0].captures) | Select-Object -First 1; $r1 = @($rs[0].captures) | Select-Object -First 1
            if ($c1 -and $r1) { Say ("{0,-18} picture size C# {1}x{2} vs Rust {3}x{4}: {5}" -f $pid2, $c1.Width, $c1.Height, $r1.Width, $r1.Height, $(if ($c1.Width -eq $r1.Width -and $c1.Height -eq $r1.Height) { 'same size' } else { 'DIFFERENT size, regions are not comparable pixel for pixel' })) }
        }
    }
}

if ($imageResults.Count -gt 0) {
    Say ''
    Say 'image comparison of paired captures (same size only; B,G,R 0..255; for manual review, no pass or fail threshold exists)'
    foreach ($m in $imageResults) {
        if (-not $m.compared) { Say ("{0,-30} not compared: {1}" -f $m.label, $m.reason); continue }
        Say ("{0,-30} differing {1}% of {2} px, mean abs {3}, rmse {4}, psnr {5} dB, max {6}, box {7}{8}" -f $m.label, (Fmt $m.differingPercent), $m.pixelsCounted, (Fmt $m.meanAbsDelta), (Fmt $m.rmse), (Fmt $m.psnrDb), $m.maxDelta, (Fmt $m.differingBox), $(if ($m.byteIdentical) { '  (files byte-identical)' } else { '' }))
        Say ("{0,-30}   histogram 0:{1} 1-4:{2} 5-16:{3} 17-64:{4} 65-255:{5}; review first: {6}" -f '', $m.histogram.delta0, $m.histogram.delta1to4, $m.histogram.delta5to16, $m.histogram.delta17to64, $m.histogram.delta65to255, ((@($m.mostDifferentTiles) | Select-Object -First 3 | ForEach-Object { "tile $($_.tile) at $($_.rect) mean $($_.meanAbsDelta)" }) -join '; '))
        Say ("{0,-30}   open {1}" -f '', $m.sideBySidePng)
        if ($m.pairComparable -eq 'incomparable') { Say ("{0,-30}   pair is marked incomparable in matrix.psd1; the numbers describe two different programs" -f '') }
    }
    if ($DiffIgnore.Count -gt 0) { Say "ignored rectangles (x,y,w,h): $($DiffIgnore -join ' ; ')" }
}

$gpuRuns = @($results | Where-Object { $_.kind -eq 'timing' -and $_.gpuDiagnostics })
$csGpuRuns = @($results | Where-Object { $_.kind -eq 'timing' -and $null -ne $_.gpuFrameMsMedian })
if ($gpuRuns.Count -gt 0 -or $csGpuRuns.Count -gt 0) {
    Say ''
    Say 'gpu figures, each in its own scope; they are listed apart and never divided by one another'
    Say '  Rust [Gpu] (opt-in, once a second after warm-up): queue_ms = latest completed GPU queue interval around the 2D pipeline, ms, excludes capture and present;'
    Say '  allocator_bytes = wgpu total_allocated_bytes, bytes of allocator state, not VRAM capacity and not a per-frame allocation. unavailable samples are counted, not zeroed.'
    Say '  C# "GPU x ms a frame" (engine log line): a different measurement with a different scope.'
    foreach ($g in ($gpuRuns | Group-Object pair, side)) {
        $x = @($g.Group)
        $q = Get-Spread @($x | ForEach-Object { $_.rustGpuQueueMsMedian })
        $samples = [int](($x | ForEach-Object { $_.gpuDiagnostics.QueueMsSamples } | Measure-Object -Sum).Sum)
        $na = [int](($x | ForEach-Object { $_.gpuDiagnostics.QueueMsUnavailable } | Measure-Object -Sum).Sum)
        Say ("  {0,-18} {1,-13} queue_ms median of run medians {2} [{3}..{4}] ({5} runs with samples, {6} samples, {7} unavailable)  worst {8}  allocator_bytes max {9}" -f $x[0].pair, $x[0].side, (Fmt $q.Median), (Fmt $q.Min), (Fmt $q.Max), $q.N, $samples, $na, (Fmt (Get-Peak @($x | ForEach-Object { $_.rustGpuQueueMsMax }))), (Fmt (@($x | ForEach-Object { $_.rustGpuAllocatorBytesMax } | Where-Object { $null -ne $_ } | Measure-Object -Maximum).Maximum)))
    }
    foreach ($g in ($csGpuRuns | Group-Object pair)) {
        $x = @($g.Group)
        $c = Get-Spread @($x | ForEach-Object { $_.gpuFrameMsMedian })
        Say ("  {0,-18} C#            gpu ms a frame median of run medians {1} [{2}..{3}]; device MB in use peak {4}" -f $x[0].pair, (Fmt $c.Median), (Fmt $c.Min), (Fmt $c.Max), (Fmt (Get-Peak @($x | ForEach-Object { $_.deviceMemInUseMBPeak }))))
    }
}

if ($resizeResults.Count -gt 0) {
    Say ''
    Say 'live resize and idle wake (sizes changed by SetWindowPos on the run own window; confirm = window system reports the size; not frame latency)'
    Say ("  idle figures are Render loop log intervals wholly inside the phase, warm-up dropped; a count of 0 means no whole interval was logged there, which is not the same as a rate of 0")
    foreach ($g in ($resizeResults | Group-Object pair)) {
        $first = $g.Group | Select-Object -First 1
        Say ("  {0} [{1}]: {2}" -f $g.Name, $first.mode, $first.idleMeaning)
        foreach ($x in ($g.Group | Sort-Object kind, side)) {
            $e = $x.evidence
            if (-not $e.windowFound) { Say ("    {0,-8} {1,-12} no window found ({2})" -f $x.side, $x.kind, (Fmt $e.stopReason)); continue }
            $ib = $e.idleBefore; $ia = $e.idleAfter
            Say ("    {0,-8} {1,-12} window {2} class {3}; backend={4} adapter={5}; idle before: {6} Render interval(s), {7}/s, {8} ms; idle after: {9} interval(s), {10}/s, {11} ms" -f $x.side, $x.kind, $e.initialClient, $e.windowClass, (Fmt $x.actualBackend), (Fmt $x.adapterName),
                $(if ($ib) { $ib.renderIntervalsCounted } else { 'n/a' }), $(if ($ib) { Fmt $ib.renderRateMedian } else { 'n/a' }), $(if ($ib) { Fmt $ib.renderMsPerTurnMedian } else { 'n/a' }),
                $(if ($ia) { $ia.renderIntervalsCounted } else { 'n/a' }), $(if ($ia) { Fmt $ia.renderRateMedian } else { 'n/a' }), $(if ($ia) { Fmt $ia.renderMsPerTurnMedian } else { 'n/a' }))
            foreach ($st in @($e.steps)) {
                $capText = ''
                $cap = @($x.captureEvidence | Where-Object { $_.step -eq $st.step } | Select-Object -First 1)
                if ($cap.Count -eq 1 -and $cap[0].picture) { $capText = "; picture $($cap[0].pictureSize) (client $($cap[0].clientSize)), equal: $($cap[0].sizeEqualsClient)" }
                Say ("      step {0} {1} -> window {2} {3}; confirm {4} s, {5} request(s); after: {6} interval(s), {7}/s, {8} ms{9}" -f $st.step, $st.requested, $st.clientAfter, $(if ($st.confirmed) { 'confirmed' } else { 'NOT confirmed' }), (Fmt $st.windowConfirmSec), $st.requests,
                    $st.postChange.renderIntervalsCounted, (Fmt $st.postChange.renderRateMedian), (Fmt $st.postChange.renderMsPerTurnMedian), $capText)
            }
        }
    }
}

if ($discovery) {
    Say ''
    Say ("csharp test discovery: {0} test(s) selected in {1} class(es), exit {2}, {3} problem(s); list in {4}" -f $discovery.total, @($discovery.byClass).Count, (Fmt $discovery.exitCode), @($discovery.problems).Count, $discovery.listFile)
    foreach ($pr in @($discovery.problems)) { Say ("  discovery problem {0}: {1}" -f $pr.Kind, $pr.Detail) }
}

$allocRuns = @($results | Where-Object { $_.kind -eq 'alloc' })
if ($allocRuns.Count -gt 0) {
    Say ''
    Say 'allocation pass (C# bytes per turn per Render loop turn; Rust has no byte counter, see its checks below)'
    foreach ($a in $allocRuns) { Say ("{0,-34} bytes/turn median {1}  valid {2}" -f $a.run, (Fmt $a.renderBytesPerTurnMedian), $a.valid) }
}

if ($checkResults.Count -gt 0) {
    Say ''
    Say 'checks (counts differ by port and are not compared; failures and skips are what matter)'
    foreach ($c in $checkResults) { Say ("{0,-30} exit {1}  scenes {2}  checks {3}  failed {4}  skipped {5}  report problems {6}  source {7}" -f $c.run, (Fmt $c.exitCode), @($c.scenes).Count, (Fmt $c.count), (Fmt $c.failed), (Fmt $c.skipped), @($c.reportProblems).Count, $c.source) }
    $csC = $checkResults | Where-Object { $_.side -eq 'CSharp' -and -not $_.allocationCheck } | Select-Object -First 1
    $rsC = $checkResults | Where-Object { $_.side -eq 'Rust' -and -not $_.allocationCheck } | Select-Object -First 1
    if ($csC -and $rsC) {
        $a = @($csC.scenes | ForEach-Object { $_.Id }); $b = @($rsC.scenes | ForEach-Object { $_.Id })
        Say ("scenes only in C#: {0}" -f $(if (@($a | Where-Object { $b -notcontains $_ }).Count) { (@($a | Where-Object { $b -notcontains $_ })) -join ', ' } else { 'none' }))
        Say ("scenes only in Rust: {0}" -f $(if (@($b | Where-Object { $a -notcontains $_ }).Count) { (@($b | Where-Object { $a -notcontains $_ })) -join ', ' } else { 'none' }))
    }
}
if ($testResult) {
    Say ''
    if ($testResult.trx) {
        Say ("csharp tests: exit {0}, {1} executed, {2} passed, {3} failed, {4} not executed (filter from tests-reviewed.csv and matrix.psd1; {5} s)" -f $testResult.exitCode, $testResult.trx.Executed, $testResult.trx.Passed, $testResult.trx.Failed, $testResult.trx.NotExecuted, $testResult.wallSec)
        foreach ($fc in @($testResult.failedByClass | Select-Object -First 25)) { Say ("  failed in {0}: {1}" -f $fc.class, $fc.failed) }
        Say ("  child processes seen during the run: {0}" -f $(if (@($testResult.childProcesses).Count) { (@($testResult.childProcesses | ForEach-Object { "$($_.name)@$($_.firstSeenSec)s$(if ($_.helper) { " (listed local helper, $($_.distinctPids) process(es) seen)" })" }) -join ', ') } else { 'none' }))
        if ($testResult.binary -and $testResult.binary.exists) { Say ("  test binary built {0}{1}; {2} source file(s) newer than it" -f $testResult.binary.builtAt, $(if ($testResult.binary.reused) { ' (reused, nothing built by this run)' } else { '' }), $testResult.binary.sourcesNewerThanBinary) }
    }
    else { Say "csharp tests: no readable report (exit $($testResult.exitCode))" }
}

Say ''
Say "failures: $($failures.Count)    unavailable: $($unavailable.Count)"
foreach ($f in $failures) { Say ("  FAIL [{0}] {1} ({2}): {3}" -f $f.stage, $f.run, $f.kind, $f.detail) }
foreach ($u in $unavailable) { Say ("  n/a  [{0}] {1}: {2} - {3}" -f $u.stage, $u.run, $u.what, $u.reason) }

# ---- files ---------------------------------------------------------------------------------------------------
$doc = [ordered]@{
    runId = $runId; generatedUtc = (Get-Date).ToUniversalTime().ToString('o'); matched = $matched
    hardware = $hardware; tools = $toolInfo; inheritedEnvironment = $inheritedEnv
    options = [ordered]@{ stages = @($stages); side = $Side; sides = @($allSides); workloads = $Workload; samples = $Sample; repetitions = $Repetitions
        durationSec = $DurationSec; logLoopsSec = $LogLoopsSec; warmupIntervals = $WarmupIntervals; resolution = $Resolution; bound = $Bound
        captureAtSec = $CaptureAtSec; shotCount = $ShotCount; shotEverySec = $ShotEvery; audio = $(if ($AudioOn) { 'on' } else { 'off' }); vsync = 'off'
        gpuMemory = [bool]$GpuMemory; gpuDiagnostics = [bool]$GpuDiagnostics; regressionPct = $RegressionPct; minValidRuns = $MinValidRuns; inputScript = $InputScript
        csharpChecksAllowlist = @($csAllow); csharpChecksNotRun = @($csChecksNotRun); driveWindows = [bool]$DriveWindows
        resize = [ordered]@{ sizes = @($resizeSizes | ForEach-Object { "$($_[0])x$($_[1])" }); idleSec = $ResizeIdleSec; settleSec = $ResizeSettleSec; confirmSec = $ResizeConfirmSec; finalIdleSec = $ResizeFinalIdleSec; windowWaitSec = $ResizeWindowWaitSec; closeGraceSec = $ResizeCloseGraceSec; captures = [bool]$ResizeCaptures }
        imageDiff = [ordered]@{ enabled = (-not $NoImageDiff); tiles = $DiffTiles; ignore = @($DiffIgnore); amplify = $DiffAmplify }
        rustOnly = [ordered]@{ spriteCount = $SpriteCount; seed = $Seed; uiCache = $UiCache } }
    catalogs = [ordered]@{ sharedGalleryIds = $sharedIds; onlyCSharp = $onlyCs; onlyRust = $onlyRs; checkScenesCSharp = $checkIdsCs; checkScenesRust = $checkIdsRs }
    builds = $buildResults; runs = $results; resize = $resizeResults; imageComparisons = $imageResults; checks = $checkResults; discovery = $discovery; tests = $testResult
    failures = $failures; unavailable = $unavailable
}
$jsonPath = Join-Path $runDir 'results.json'
[System.IO.File]::WriteAllText($jsonPath, ($doc | ConvertTo-Json -Depth 9), $utf8)
$csvPath = Join-Path $runDir 'results.csv'
if ($results.Count -gt 0) {
    $results | Select-Object * -ExcludeProperty loops, notes, env, captures, gpuDiagnostics |
        ConvertTo-Csv -NoTypeInformation | ForEach-Object { $_ } | Set-Content -LiteralPath $csvPath -Encoding UTF8
}
$mdPath = Join-Path $runDir 'summary.md'
$fence = '```'
[System.IO.File]::WriteAllText($mdPath, ($fence + "text`r`n" + ($summary -join "`r`n") + "`r`n" + $fence + "`r`n"), $utf8)
Write-Host "results: $jsonPath"
Write-Host "         $mdPath"
if ($results.Count -gt 0) { Write-Host "         $csvPath" }
if ($failures.Count -gt 0) { Write-Host 'RESULT: FAIL (see failures above and in results.json)'; exit 1 }
if ($unavailable.Count -gt 0) { Write-Host 'RESULT: INCOMPLETE (nothing failed, but the items marked n/a produced no evidence)'; exit 3 }
Write-Host 'RESULT: every run exited as planned and every requested value was available. This is not a correctness or parity verdict.'
exit 0
