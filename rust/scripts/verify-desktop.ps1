<#
.SYNOPSIS
  Live checks of the four desktop productivity samples (hello_desktop_app, acrylic_bank,
  sales_dashboard, system_monitor) through their own windows, with real input and real surface
  readbacks.

.DESCRIPTION
  Each scenario starts a fresh process of one sample in a unique run folder, with APPDATA and
  LOCALAPPDATA pointed inside that folder so nothing of the user's saved state is read or written,
  and has the engine write a real GPU surface readback every half second. The runner then follows
  a workflow with input posted to that process's own window only (mouse, keys, resize,
  close), plays typed text and shortcut chords through the engine's own input script, and checks the readbacks it
  gets: a region changed after a step, a frame is drawn and not blank, a file the sample was told
  to save was written during this run. It never sends global input, never changes the foreground
  window, and only touches windows of processes it started or their descendants.

  The execution phase takes the machine-wide named mutex Local\HorizonPhase1LiveDesktop, so two
  headed runs never overlap. A run that cannot get it within -MutexWaitSeconds ends with exit 4
  and says so. -QuietFrom/-QuietUntil keep a run out of a reserved interval (UTC).

  No timing is measured or claimed here: waits are fixed gaps between steps, and nothing is read
  from the frame statistics.

  Exit codes: 0 every scenario passed; 1 a check failed; 2 usage or missing binary; 3 skipped (a
  dry run, or the quiet interval); 4 the desktop slot was taken by another run.

.EXAMPLE
  # What would run, with nothing launched:
  .\scripts\verify-desktop.ps1 -DryRun

.EXAMPLE
  # Compare one readback per application against the four C# reference frames:
  .\scripts\verify-desktop.ps1 -Execute -FirstFrames

.EXAMPLE
  # Build the four samples into the shared target, then run every scenario:
  .\scripts\verify-desktop.ps1 -Build -Execute

.EXAMPLE
  # Use the same workflow checks with locked optimized executables, without timing them:
  .\scripts\verify-desktop.ps1 -Build -Release -Execute

.EXAMPLE
  # One sample's scenarios, with the pictures kept under a chosen folder:
  .\scripts\verify-desktop.ps1 -Execute -Sample hello_desktop_app -OutputRoot C:\path\desktop-runs
#>
[CmdletBinding()]
param(
    [ValidateSet('all', 'hello_desktop_app', 'acrylic_bank', 'sales_dashboard', 'system_monitor')]
    [string] $Sample = 'all',
    [string] $Scenario = '',
    # Child-only wgpu selection. A requested backend must announce itself.
    [ValidateSet('inherit', 'dx12', 'vulkan', 'default')][string] $Backend = 'inherit',
    [switch] $FirstFrames,
    [string] $TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1' }),
    [string] $OutputRoot = $(Join-Path ($(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1' })) 'desktop-runs'),
    [switch] $Build,
    [switch] $Release,
    [switch] $Execute,
    [switch] $DryRun,
    [switch] $AllowStale,
    [string] $ReferenceDir = $(Join-Path $env:LOCALAPPDATA 'HorizonReferencePhase1\reference-captures'),
    [ValidateRange(1, 3600)][int] $MutexWaitSeconds = 120,
    [string] $QuietFrom = '',
    [string] $QuietUntil = ''
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$here = Join-Path $PSScriptRoot 'verify-desktop'
. (Join-Path $here 'driver.ps1')
. (Join-Path $here 'images.ps1')
. (Join-Path $here 'runner.ps1')
. (Join-Path $here 'scenarios.ps1')

if (-not $Execute -and -not $DryRun -and -not $Build) {
    Write-Output 'Nothing to do: pass -DryRun to list the scenarios, -Build to build the samples, -Execute to run them.'
    exit 2
}

$buildProfile = if ($Release) { 'release' } else { 'debug' }
$examplesDir = Join-Path $TargetDir "$buildProfile\examples"
$plans = @(Get-DesktopScenarios)
if ($Sample -ne 'all') { $plans = @($plans | Where-Object { $_.Sample -eq $Sample }) }
if ($FirstFrames) { $plans = @($plans | Where-Object { $_.Reference }) }
if ($Scenario) { $plans = @($plans | Where-Object { $_.Name -eq $Scenario }) }
if (-not $plans.Count) { Write-Error 'No scenario matches.'; exit 2 }

if ($DryRun) {
    Write-Output "Dry run: nothing is launched. Target $examplesDir, output $OutputRoot."
    foreach ($p in $plans) {
        $exe = Join-Path $examplesDir "$($p.Sample).exe"
        Write-Output ("{0,-34} {1,-18} steps {2,2}  checks {3,2}  exe {4}" -f $p.Name, $p.Sample, $p.Steps.Count, $p.Checks.Count, $(if (Test-Path -LiteralPath $exe) { 'present' } else { 'not built' }))
        foreach ($s in $p.Steps) { Write-Output ("    +{0,5:0.0}s {1,-9} {2}" -f $s.At, $s.Kind, $s.Name) }
        foreach ($c in $p.Checks) { Write-Output ("    check {0,-10} {1}" -f $c.Type, $c.Name) }
    }
    exit 3
}

if ($Build) {
    $env:CARGO_TARGET_DIR = $TargetDir
    if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '3' }
    $env:CARGO_INCREMENTAL = '0'
    $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
    $names = @($plans | ForEach-Object { $_.Sample } | Select-Object -Unique)
    $arguments = @('build', '--locked')
    if ($Release) { $arguments += '--release' }
    foreach ($n in $names) { $arguments += @('--example', $n) }
    Write-Output "cargo $($arguments -join ' ') in $TargetDir"
    Push-Location $root
    try { & cargo @arguments; $code = $LASTEXITCODE } finally { Pop-Location }
    if ($code -ne 0) { Write-Error "cargo build failed with $code"; exit 2 }
    if (-not $Execute) { exit 0 }
}

# Stale-binary guard: a sample must have been built after its source and its folder last changed.
$missing = @()
$stale = @()
foreach ($name in @($plans | ForEach-Object { $_.Sample } | Select-Object -Unique)) {
    $exe = Join-Path $examplesDir "$name.exe"
    if (-not (Test-Path -LiteralPath $exe)) { $missing += $name; continue }
    $built = (Get-Item -LiteralPath $exe).LastWriteTime
    $sources = @(Get-Item -LiteralPath (Join-Path $root "examples\$name.rs")) +
        @(Get-ChildItem -LiteralPath (Join-Path $root "examples\$name") -Filter '*.rs' -ErrorAction SilentlyContinue)
    $sources += @(Get-ChildItem -LiteralPath (Join-Path $root 'examples\desktop_support') -Filter '*.rs')
    # Reject stale binaries from before the input and UI fixes even if the sample itself is unchanged.
    foreach ($part in 'tree_widget.rs','panels.rs','menus.rs','lists.rs','runtime.rs') {
        $sources += Get-Item -LiteralPath (Join-Path $root "crates\horizon-ui\src\$part")
    }
    $sources += Get-Item -LiteralPath (Join-Path $root 'crates\horizon-input\src\script.rs')
    $newest = ($sources | Sort-Object LastWriteTime -Descending | Select-Object -First 1)
    if ($newest.LastWriteTime -gt $built) { $stale += "$name (built $built, $($newest.Name) changed $($newest.LastWriteTime))" }
}
if ($missing.Count) { Write-Error "Not built in ${examplesDir}: $($missing -join ', '). Run with -Build."; exit 2 }
if ($stale.Count -and -not $AllowStale) { Write-Error ("Stale binary, rebuild with -Build or pass -AllowStale: " + ($stale -join '; ')); exit 2 }

# Quiet interval: do not start a run that would reach into a reserved interval.
if ($QuietFrom -and $QuietUntil) {
    $from = [datetime]::Parse($QuietFrom).ToUniversalTime()
    $until = [datetime]::Parse($QuietUntil).ToUniversalTime()
    $now = (Get-Date).ToUniversalTime()
    $needs = 0
    foreach ($p in $plans) {
        $last = ($p.Steps | Measure-Object -Property At -Maximum).Maximum
        $needs += 12 + $last + $p.Tail
    }
    $end = $now.AddSeconds($needs)
    if ($end -gt $from -and $now -lt $until) {
        Write-Warning "A run of about $([int]$needs) s from $now would reach the quiet interval $from - $until UTC; skipped."
        exit 3
    }
}

$stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Path $OutputRoot -Force | Out-Null
$all = New-Object System.Collections.Generic.List[object]
$ran = Invoke-LiveDesktopSlot -WaitSeconds $MutexWaitSeconds -Body {
    $binaries = @{}
    foreach ($p in $plans) {
        $exe = Join-Path $examplesDir "$($p.Sample).exe"
        Write-Output "== $($p.Name) ($($p.Sample))"
        if (-not $binaries.ContainsKey($exe)) {
            $binaries[$exe] = [pscustomobject]@{
                Profile = $buildProfile
                Path = $exe
                BuiltUtc = (Get-Item -LiteralPath $exe).LastWriteTimeUtc.ToString('o')
                Sha256 = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
            }
        }
        $r = Invoke-Scenario $p $exe $OutputRoot $ReferenceDir
        Add-Member -InputObject $r -NotePropertyName Binary -NotePropertyValue $binaries[$exe]
        $all.Add($r)
        foreach ($n in $r.Notes) { Write-Output "   note: $n" }
        foreach ($c in $r.Results) { Write-Output ("   {0} {1}: {2}" -f $(if ($c.Passed) { 'pass' } else { 'FAIL' }), $c.Name, $c.Detail) }
        Write-Output "   pictures: $($r.Dir)"
    }
}
if (-not $ran) {
    Write-Warning "The desktop slot (Local\HorizonPhase1LiveDesktop) was held by another run for $MutexWaitSeconds s; nothing was launched."
    exit 4
}
$summary = Join-Path $OutputRoot ("desktop-{0}-{1}.json" -f $stamp, [guid]::NewGuid().ToString('N'))
ConvertTo-Json -InputObject $all.ToArray() -Depth 6 | Set-Content -LiteralPath $summary -Encoding UTF8
Write-Output "Scenario report $summary"
if ($all.Count -ne $plans.Count) { throw "Incomplete desktop run: $($all.Count) of $($plans.Count) scenarios returned." }
$failed = @($all | Where-Object { -not $_.Passed })
Write-Output ''
Write-Output ("{0} scenarios, {1} passed, {2} failed" -f $all.Count, ($all.Count - $failed.Count), $failed.Count)
if ($failed.Count) { exit 1 }
exit 0
